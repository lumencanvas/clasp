//! The live signal tap over a WebSocket. Signals are sent in batches every
//! 100 ms, at most [`BATCH_MAX`] each; the rest of a busy interval is
//! counted, not sent, so a page never falls behind a busy router.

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
/// Taps one person may have open at once.
const TAPS_EACH: usize = 2;
/// How long a batch may take to send before the page counts as gone: one
/// that stops reading must not hold its tap, or its sign-in, open.
const SEND_LIMIT: Duration = Duration::from_secs(10);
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
    let asked: Vec<&str> = query
        .patterns
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if asked.is_empty() || asked.len() > PATTERNS_MAX {
        return Err(ApiError::bad(format!(
            "Watch 1 to {PATTERNS_MAX} patterns."
        )));
    }
    // A developer watches inside their namespaces: everything means each
    // of them.
    let mut patterns: Vec<String> = Vec::new();
    for pattern in asked {
        for p in caller.within(pattern)? {
            if !patterns.contains(&p) {
                patterns.push(p);
            }
        }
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
    let slot = Slot::take(&state, &caller.user.name)
        .map_err(|why| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, why))?;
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
        run(socket, tap, &state, &caller).await;
        drop(slot);
    }))
}

/// One of the [`TAPS_MAX`] tap slots, at most [`TAPS_EACH`] a person,
/// given back when dropped, whether the WebSocket ran or the upgrade never
/// finished.
struct Slot(Shared, String);

impl Slot {
    fn take(state: &Shared, person: &str) -> Result<Self, String> {
        let mut taps = state.taps.lock().unwrap();
        if taps.values().sum::<usize>() >= TAPS_MAX {
            return Err(format!(
                "{TAPS_MAX} taps are open already. Close one first."
            ));
        }
        let mine = taps.entry(person.to_string()).or_default();
        if *mine >= TAPS_EACH {
            return Err(format!(
                "You have {TAPS_EACH} taps open already. Close one first."
            ));
        }
        *mine += 1;
        Ok(Self(state.clone(), person.to_string()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut taps = self.0.taps.lock().unwrap();
        if let Some(mine) = taps.get_mut(&self.1) {
            *mine -= 1;
            if *mine == 0 {
                taps.remove(&self.1);
            }
        }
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
    /// Who wrote it: for a param whose revision is still the stored one.
    #[serde(skip_serializing_if = "Option::is_none")]
    w: Option<String>,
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
            w: None,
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
            w: None,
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

async fn run(mut socket: WebSocket, mut tap: Tap, state: &Shared, caller: &Caller) {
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
                // Checked without counting as activity: an open tap does not
                // keep a sign-in from ending when its page goes idle.
                if ticks % 50 == 0 && !caller.still_valid(state) {
                    let _ = tokio::time::timeout(SEND_LIMIT, socket.send(WsMessage::Close(None))).await;
                    break;
                }
                if pending.is_empty() && skipped == 0 {
                    continue;
                }
                for item in pending.iter_mut().filter(|i| i.k == "set") {
                    if let Some(r) = item.r {
                        item.w = state.router.writer_of(&item.a, r);
                    }
                }
                let batch = Batch { items: &pending, skipped, dropped: tap.dropped() };
                let text = serde_json::to_string(&batch).unwrap_or_default();
                match tokio::time::timeout(SEND_LIMIT, socket.send(WsMessage::Text(text.into()))).await {
                    Ok(Ok(())) => {}
                    _ => break,
                }
                pending.clear();
                skipped = 0;
            }
        }
    }
}
