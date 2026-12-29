//! Diagnostics: is it healthy, who is falling behind, what clients are told
//! no, and the host's log level, metrics and recent warnings. Seeing it is
//! for everyone signed in; changing the log level is for operators, and is
//! audited.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use clasp_router::{DropCounts, Refusal, SessionInfo};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::diagnostics_host::{Check, HostDiagnostics, LogLevel, LogLine};
use crate::history::Window;

/// The most clients each list shows.
const MOST_LISTED: usize = 50;

pub(crate) fn host(state: &Shared) -> Option<Arc<dyn HostDiagnostics>> {
    state.diagnostics.read().unwrap().clone()
}

fn ago_ms(at: SystemTime) -> u64 {
    SystemTime::now()
        .duration_since(at)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Serialize)]
pub(crate) struct Behind {
    id: String,
    name: String,
    transport: Option<&'static str>,
    address: Option<String>,
    queued: usize,
    queued_bytes: usize,
    dropped: u64,
    drops: Drops,
    frames_out: u64,
    connected_s: u64,
}

#[derive(Serialize)]
pub(crate) struct Drops {
    param: u64,
    event: u64,
    stream: u64,
    gesture: u64,
    timeline: u64,
}

impl From<DropCounts> for Drops {
    fn from(d: DropCounts) -> Self {
        Self {
            param: d.param,
            event: d.event,
            stream: d.stream,
            gesture: d.gesture,
            timeline: d.timeline,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Told {
    code: u16,
    message: String,
    address: Option<String>,
    ago_ms: u64,
}

impl From<Refusal> for Told {
    fn from(r: Refusal) -> Self {
        Self {
            code: r.code,
            message: crate::redact::redact(&r.message),
            address: r.address,
            ago_ms: ago_ms(r.at),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Offender {
    id: String,
    name: String,
    subject: Option<String>,
    refused: u64,
    last: Option<Told>,
}

#[derive(Serialize)]
pub(crate) struct RefusedHelloBody {
    name: String,
    transport: Option<&'static str>,
    /// The address it connected from.
    from: Option<String>,
    #[serde(flatten)]
    told: Told,
}

#[derive(Serialize)]
pub(crate) struct CodeBody {
    code: u16,
    /// In the window asked for.
    count: u64,
    /// Since the router started.
    total: u64,
    /// What the newest refusal of this code said.
    last_message: String,
}

#[derive(Serialize)]
pub(crate) struct RefusedBody {
    codes: Vec<CodeBody>,
    clients: Vec<Offender>,
    hellos: Vec<RefusedHelloBody>,
}

#[derive(Serialize)]
pub(crate) struct DiagnosticsBody {
    /// When the console began counting, in seconds since the Unix epoch.
    since: u64,
    behind: Vec<Behind>,
    refused: RefusedBody,
    log: Option<LogLevel>,
    /// `None` when the host keeps no warnings.
    warnings: Option<Vec<LogLine>>,
}

#[derive(Deserialize)]
pub(crate) struct WindowQuery {
    window: Option<String>,
}

pub(crate) fn window(text: Option<&str>) -> Result<Window, ApiError> {
    match text {
        None => Ok(Window::Hour),
        Some(text) => {
            Window::parse(text).ok_or_else(|| ApiError::bad("The window is 1h, 24h or 7d."))
        }
    }
}

fn behind(sessions: &[SessionInfo]) -> Vec<Behind> {
    let mut out: Vec<_> = sessions
        .iter()
        .filter(|s| !s.internal)
        .filter(|s| s.dropped > 0 || s.queued.is_some_and(|q| q.0 > 0))
        .map(|s| Behind {
            id: s.id.clone(),
            name: s.name.clone(),
            transport: s.peer.map(|p| p.transport),
            address: s.peer.and_then(|p| p.addr).map(|a| a.to_string()),
            queued: s.queued.map(|q| q.0).unwrap_or(0),
            queued_bytes: s.queued.map(|q| q.1).unwrap_or(0),
            dropped: s.dropped,
            drops: s.drops.into(),
            frames_out: s.frames_out,
            connected_s: s.connected_for.as_secs(),
        })
        .collect();
    out.sort_by(|a, b| b.queued.cmp(&a.queued).then(b.dropped.cmp(&a.dropped)));
    out.truncate(MOST_LISTED);
    out
}

fn refused(state: &Shared, sessions: Vec<SessionInfo>, window: Window) -> RefusedBody {
    let totals = state.router.refusals();
    let in_window: BTreeMap<u16, u64> = state.refused.window(window.seconds(), crate::files::now());
    let mut codes: Vec<CodeBody> = totals
        .into_iter()
        .map(|t| CodeBody {
            code: t.code,
            count: in_window.get(&t.code).copied().unwrap_or(0),
            total: t.count,
            last_message: crate::redact::redact(&t.last_message),
        })
        .collect();
    codes.sort_by(|a, b| b.count.cmp(&a.count).then(b.total.cmp(&a.total)));
    let mut clients: Vec<Offender> = sessions
        .into_iter()
        .filter(|s| !s.internal && s.refused > 0)
        .map(|s| Offender {
            id: s.id,
            name: s.name,
            subject: s.subject,
            refused: s.refused,
            last: s.last_refusal.map(Told::from),
        })
        .collect();
    clients.sort_by_key(|c| std::cmp::Reverse(c.refused));
    clients.truncate(MOST_LISTED);
    let hellos = state
        .router
        .refused_hellos()
        .into_iter()
        .map(|h| RefusedHelloBody {
            name: h.name,
            transport: h.peer.map(|p| p.transport),
            from: h.peer.and_then(|p| p.addr).map(|a| a.ip().to_string()),
            told: h.refusal.into(),
        })
        .collect();
    RefusedBody {
        codes,
        clients,
        hellos,
    }
}

pub(crate) fn warnings(host: Option<&Arc<dyn HostDiagnostics>>) -> Option<Vec<LogLine>> {
    host?.warnings().map(|lines| {
        lines
            .into_iter()
            .map(|line| LogLine {
                message: crate::redact::redact(&line.message),
                ..line
            })
            .collect()
    })
}

pub(crate) fn body(state: &Shared, window: Window) -> DiagnosticsBody {
    let sessions = state.router.sessions();
    let host = host(state);
    DiagnosticsBody {
        since: state.history.since(),
        behind: behind(&sessions),
        refused: refused(state, sessions, window),
        log: host.as_ref().and_then(|h| h.log_level()),
        warnings: warnings(host.as_ref()),
    }
}

pub(crate) async fn diagnostics(
    State(state): State<Shared>,
    _: Caller,
    Query(query): Query<WindowQuery>,
) -> ApiResult<DiagnosticsBody> {
    let window = window(query.window.as_deref())?;
    Ok(Json(body(&state, window)))
}

#[derive(Serialize)]
pub(crate) struct ChecksBody {
    /// Milliseconds since the Unix epoch.
    ran_at: u64,
    checks: Vec<Check>,
}

/// The console's checks and the host's, the host's first.
pub(crate) async fn run_checks(state: &Shared) -> Vec<Check> {
    let mut checks = match host(state) {
        Some(host) => host.checks().await.unwrap_or_else(|reason| {
            vec![Check::new(
                "host",
                "Host",
                "The host's own checks",
                crate::diagnostics_host::CheckState::Bad,
                format!("They could not run: {reason}"),
            )]
        }),
        None => Vec::new(),
    };
    let own = Arc::clone(state);
    let own = super::blocking(move || crate::checks::own(&own))
        .await
        .unwrap_or_default();
    checks.extend(own);
    checks
}

pub(crate) async fn checks(State(state): State<Shared>, _: Caller) -> ApiResult<ChecksBody> {
    let checks = run_checks(&state).await;
    let ran_at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(Json(ChecksBody { ran_at, checks }))
}

#[derive(Deserialize)]
pub(crate) struct LogLevelBody {
    filter: String,
}

/// The log filter now and at start, for a host that can change it.
pub(crate) async fn log_level(State(state): State<Shared>, _: Caller) -> ApiResult<LogLevel> {
    host(&state)
        .and_then(|host| host.log_level())
        .map(Json)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "This host cannot change its log level while it runs.",
            )
        })
}

/// Change the log filter until the host restarts.
pub(crate) async fn set_log_level(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<LogLevelBody>,
) -> ApiResult<LogLevel> {
    caller.may(Action::SetLogLevel)?;
    let filter = body.filter.trim();
    if filter.is_empty() || filter.len() > 500 {
        return Err(ApiError::bad(
            "Give a filter as RUST_LOG spells it, such as info or info,clasp_router=debug.",
        ));
    }
    let host = host(&state).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "This host cannot change its log level while it runs.",
        )
    })?;
    let level = host.set_log_level(filter).map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "set-log-level",
        &level.current,
        None,
        Some(caller.ip.to_string()),
    );
    Ok(Json(level))
}

/// The host's metrics as Prometheus text.
pub(crate) async fn metrics(State(state): State<Shared>, _: Caller) -> Response {
    match host(&state).and_then(|h| h.metrics()) {
        Some(text) => (
            [(
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )],
            text,
        )
            .into_response(),
        None => ApiError::new(
            StatusCode::NOT_FOUND,
            "This relay records no metrics: start it with --metrics-port to turn them on.",
        )
        .into_response(),
    }
}
