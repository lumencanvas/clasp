//! The live signal tap over a WebSocket. Signals are sent in batches every
//! 100 ms, at most [`BATCH_MAX`] each; the rest of a busy interval is
//! counted, not sent, so a page never falls behind a busy router.

use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use clasp_core::{Message, Scope, SignalType, Value};
use clasp_router::{Tap, TapOptions};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{ApiError, Shared};

/// Taps open at once across every person.
const TAPS_MAX: usize = 8;
const BATCH_EVERY: Duration = Duration::from_millis(100);
const BATCH_MAX: usize = 400;
const PATTERNS_MAX: usize = 8;

#[derive(Deserialize)]
pub(crate) struct TapQuery {
    /// Comma-separated patterns.
    #[serde(default = "everything")]
    patterns: String,
    /// Comma-separated signal types; empty for all.
    #[serde(default)]
    types: String,
}

fn everything() -> String {
    "/**".to_string()
}

fn signal_type(name: &str) -> Option<SignalType> {
    Some(match name {
        "param" => SignalType::Param,
        "event" => SignalType::Event,
        "stream" => SignalType::Stream,
        "gesture" => SignalType::Gesture,
        "timeline" => SignalType::Timeline,
        _ => return None,
    })
}

pub(crate) async fn upgrade(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<TapQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let patterns: Vec<String> = query
        .patterns
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect();
    if patterns.is_empty() || patterns.len() > PATTERNS_MAX {
        return Err(ApiError::bad(format!(
            "Watch 1 to {PATTERNS_MAX} patterns."
        )));
    }
    let mut types = Vec::new();
    for name in query
        .types
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        types.push(
            signal_type(name).ok_or_else(|| ApiError::bad(format!("No signal type {name}.")))?,
        );
    }
    let slot = Slot::take(&state).ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{TAPS_MAX} taps are open already. Close one first."),
        )
    })?;
    let opened = state
        .router
        .tap(TapOptions {
            patterns,
            types,
            actor: caller.user.name.clone(),
            scopes: vec![Scope::parse("read:/**").expect("valid scope")],
            buffer: 4096,
        })
        .await;
    let tap = opened.map_err(|error| ApiError::bad(error.to_string()))?;
    Ok(ws.on_upgrade(move |socket| async move {
        run(socket, tap, &state, &caller.token).await;
        drop(slot);
    }))
}

/// One of the [`TAPS_MAX`] tap slots, given back when dropped, whether
/// the WebSocket ran or the upgrade never finished.
struct Slot(Shared);

impl Slot {
    fn take(state: &Shared) -> Option<Self> {
        if state.taps.fetch_add(1, Ordering::SeqCst) >= TAPS_MAX {
            state.taps.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(state.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.taps.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Serialize)]
struct Item {
    /// `set`, `publish` or `error`.
    k: &'static str,
    a: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    v: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    r: Option<u64>,
    /// Milliseconds since the Unix epoch, when the console saw it.
    t: u64,
}

#[derive(Serialize)]
struct Batch<'a> {
    items: &'a [Item],
    /// Signals in this interval that were not sent.
    skipped: usize,
    /// Signals the router dropped for this tap so far.
    dropped: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn items(message: Message, out: &mut Vec<Item>) {
    let t = now_ms();
    match message {
        Message::Set(set) => out.push(Item {
            k: "set",
            a: set.address,
            s: Some("param".into()),
            v: Some(set.value),
            r: set.revision,
            t,
        }),
        Message::Publish(publish) => out.push(Item {
            k: "publish",
            a: publish.address,
            s: publish.signal.map(|s| format!("{s:?}").to_lowercase()),
            v: publish.value.or(publish.payload).or(publish
                .samples
                .map(|s| Value::Array(s.into_iter().map(Value::Float).collect()))),
            r: None,
            t,
        }),
        Message::Bundle(bundle) => {
            for inner in bundle.messages {
                items(inner, out);
            }
        }
        _ => {}
    }
}

async fn run(mut socket: WebSocket, mut tap: Tap, state: &Shared, token: &str) {
    let mut pending: Vec<Item> = Vec::new();
    let mut skipped = 0usize;
    let mut tick = tokio::time::interval(BATCH_EVERY);
    let mut ticks = 0u32;
    loop {
        tokio::select! {
            message = tap.recv() => {
                let Some(message) = message else { break };
                let before = pending.len();
                if before >= BATCH_MAX {
                    skipped += 1;
                    continue;
                }
                items(message, &mut pending);
                if pending.len() > BATCH_MAX {
                    skipped += pending.len() - BATCH_MAX;
                    pending.truncate(BATCH_MAX);
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
            _ = tick.tick() => {
                ticks += 1;
                if ticks % 50 == 0 && state.accounts.current(token).is_none() {
                    let _ = socket.send(WsMessage::Close(None)).await;
                    break;
                }
                if pending.is_empty() && skipped == 0 {
                    continue;
                }
                let batch = Batch { items: &pending, skipped, dropped: tap.dropped() };
                let text = serde_json::to_string(&batch).unwrap_or_default();
                if socket.send(WsMessage::Text(text.into())).await.is_err() {
                    break;
                }
                pending.clear();
                skipped = 0;
            }
        }
    }
}
