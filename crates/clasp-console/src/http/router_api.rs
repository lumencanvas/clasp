//! The router as the console shows it: counts, clients, the address
//! space, and the host program's settings.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use clasp_core::Value;
use clasp_router::{AdminError, ParamInfo, SessionInfo, SubscriptionInfo};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::host::HostInfo;

#[derive(Serialize)]
pub(crate) struct Overview {
    name: String,
    pod_id: String,
    security: String,
    sessions: usize,
    max_sessions: usize,
    subscriptions: usize,
    params: usize,
    signals: usize,
    clustered: bool,
    /// Samples for the window asked for (`?window=1h`, `24h` or `7d`).
    history: Vec<crate::history::Sample>,
    /// When the history begins, in seconds since the Unix epoch.
    since: u64,
    /// The newest five-second sample.
    latest: Option<crate::history::Sample>,
    /// Clients connected now, by how they connect.
    transports: std::collections::BTreeMap<String, usize>,
    /// The client with the longest send queue now, if any has one.
    slowest: Option<Slowest>,
    product: String,
    version: String,
    notes: Vec<crate::host::Note>,
}

#[derive(Serialize)]
pub(crate) struct Slowest {
    id: String,
    name: String,
    queued: usize,
    dropped: u64,
}

#[derive(Deserialize)]
pub(crate) struct OverviewQuery {
    #[serde(default)]
    window: Option<String>,
}

pub(crate) async fn overview(
    State(state): State<Shared>,
    _: Caller,
    Query(query): Query<OverviewQuery>,
) -> ApiResult<Overview> {
    let window = match query.window.as_deref() {
        None => crate::history::Window::Hour,
        Some(text) => crate::history::Window::parse(text)
            .ok_or_else(|| ApiError::bad("The window is 1h, 24h or 7d."))?,
    };
    let stats = state.router.stats();
    let mut transports = std::collections::BTreeMap::new();
    let mut slowest: Option<Slowest> = None;
    for s in state.router.sessions().into_iter().filter(|s| !s.internal) {
        let kind = if s
            .features
            .iter()
            .any(|f| f == clasp_bridge_host::BRIDGE_FEATURE)
        {
            "bridge"
        } else {
            s.peer.map(|p| p.transport).unwrap_or("other")
        };
        *transports.entry(kind.to_string()).or_insert(0) += 1;
        let queued = s.queued.map(|q| q.0).unwrap_or(0);
        if queued > 0 && slowest.as_ref().is_none_or(|w| queued > w.queued) {
            slowest = Some(Slowest {
                id: s.id,
                name: s.name,
                queued,
                dropped: s.dropped,
            });
        }
    }
    let host = state.host.read().unwrap();
    Ok(Json(Overview {
        name: stats.name,
        pod_id: stats.pod_id,
        security: format!("{:?}", stats.security_mode).to_lowercase(),
        sessions: stats.sessions,
        max_sessions: stats.max_sessions,
        subscriptions: stats.subscriptions,
        params: stats.params,
        signals: stats.signals,
        clustered: stats.clustered,
        history: state.history.window(window),
        since: state.history.since(),
        latest: state.history.latest(),
        transports,
        slowest,
        product: host.product.clone(),
        version: host.version.clone(),
        notes: host.notes.clone(),
    }))
}

#[derive(Serialize)]
pub(crate) struct HostBody {
    #[serde(flatten)]
    info: HostInfo,
    reach: crate::reach::Reach,
}

pub(crate) async fn host(State(state): State<Shared>, _: Caller) -> ApiResult<HostBody> {
    let info = state.host.read().unwrap().clone();
    let reach = tokio::task::spawn_blocking(crate::reach::reach)
        .await
        .unwrap_or_default();
    Ok(Json(HostBody { info, reach }))
}

#[derive(Serialize)]
pub(crate) struct SessionBody {
    id: String,
    name: String,
    features: Vec<String>,
    subject: Option<String>,
    /// The console key it connected with, by its label.
    key_label: Option<String>,
    authenticated: bool,
    scopes: Vec<String>,
    transport: Option<&'static str>,
    address: Option<String>,
    connected_s: u64,
    idle_s: u64,
    subscriptions: usize,
    dropped: u64,
    /// Seconds since the Unix epoch.
    token_expires_at: Option<u64>,
    internal: bool,
    frames_in: u64,
    frames_out: u64,
    /// Messages waiting in its send queue, when the transport keeps one.
    queued: Option<usize>,
    queued_bytes: Option<usize>,
}

fn secs(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl From<SessionInfo> for SessionBody {
    fn from(info: SessionInfo) -> Self {
        Self {
            id: info.id,
            name: info.name,
            features: info.features,
            subject: info.subject,
            key_label: None,
            authenticated: info.authenticated,
            scopes: info.scopes,
            transport: info.peer.map(|p| p.transport),
            address: info.peer.and_then(|p| p.addr).map(|a| a.to_string()),
            connected_s: info.connected_for.as_secs(),
            idle_s: info.idle_for.as_secs(),
            subscriptions: info.subscriptions,
            dropped: info.dropped,
            token_expires_at: info.token_expires_at.map(secs),
            internal: info.internal,
            frames_in: info.frames_in,
            frames_out: info.frames_out,
            queued: info.queued.map(|q| q.0),
            queued_bytes: info.queued.map(|q| q.1),
        }
    }
}

/// The body for a session, with the label of the console key it holds.
fn labelled(state: &Shared, info: SessionInfo) -> SessionBody {
    let mut body = SessionBody::from(info);
    if let (Some(subject), Some(keys)) = (&body.subject, state.keys.read().unwrap().as_ref()) {
        body.key_label = keys.label_of(subject);
    }
    body
}

pub(crate) async fn sessions(
    State(state): State<Shared>,
    _: Caller,
) -> ApiResult<Vec<SessionBody>> {
    Ok(Json(
        state
            .router
            .sessions()
            .into_iter()
            .map(|info| labelled(&state, info))
            .collect(),
    ))
}

#[derive(Serialize)]
pub(crate) struct SubscriptionBody {
    id: u32,
    pattern: String,
    types: Vec<String>,
}

impl From<SubscriptionInfo> for SubscriptionBody {
    fn from(info: SubscriptionInfo) -> Self {
        Self {
            id: info.id,
            pattern: info.pattern,
            types: info
                .types
                .iter()
                .map(|t| format!("{t:?}").to_lowercase())
                .collect(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct SessionDetail {
    #[serde(flatten)]
    session: SessionBody,
    subscription_list: Vec<SubscriptionBody>,
}

pub(crate) async fn session(
    State(state): State<Shared>,
    _: Caller,
    Path(id): Path<String>,
) -> ApiResult<SessionDetail> {
    let info = state
        .router
        .session(&id)
        .ok_or_else(|| ApiError::not_found("client"))?;
    Ok(Json(SessionDetail {
        session: labelled(&state, info),
        subscription_list: state
            .router
            .subscriptions_of(&id)
            .into_iter()
            .map(Into::into)
            .collect(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct DisconnectBody {
    #[serde(default)]
    reason: String,
}

pub(crate) async fn disconnect(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
    Json(body): Json<DisconnectBody>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::Disconnect)?;
    let reason = body.reason.trim();
    let message = if reason.is_empty() {
        "Disconnected by an operator".to_string()
    } else {
        format!(
            "Disconnected by an operator: {}",
            reason.chars().take(200).collect::<String>()
        )
    };
    let target = state
        .router
        .session(&id)
        .map(|s| s.subject.unwrap_or(s.name))
        .unwrap_or_default();
    if !state.router.disconnect(&id, &message).await {
        return Err(ApiError::not_found("client"));
    }
    state.accounts.audit.record(
        &caller.user.name,
        "disconnect",
        &format!("{id} ({target})"),
        (!reason.is_empty()).then(|| reason.to_string()),
        Some(caller.ip.to_string()),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct ParamsQuery {
    #[serde(default = "everything")]
    pattern: String,
    #[serde(default = "page")]
    limit: usize,
    /// Only addresses that start with this text.
    #[serde(default)]
    starts_with: String,
}

fn everything() -> String {
    "/**".to_string()
}

fn page() -> usize {
    500
}

#[derive(Serialize)]
pub(crate) struct ParamBody {
    address: String,
    value: Value,
    revision: u64,
    writer: String,
    /// Milliseconds since the Unix epoch.
    written_at: u64,
    lock_holder: Option<String>,
}

impl From<ParamInfo> for ParamBody {
    fn from(info: ParamInfo) -> Self {
        Self {
            address: info.address,
            value: info.value,
            revision: info.revision,
            writer: info.writer,
            written_at: info.written_at_us / 1000,
            lock_holder: info.lock_holder,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct ParamsBody {
    params: Vec<ParamBody>,
    total: usize,
}

pub(crate) fn admin_error(error: AdminError) -> ApiError {
    match error {
        AdminError::InvalidAddress(reason) => {
            ApiError::bad(format!("That address is not valid: {reason}"))
        }
        AdminError::Refused(reason) => ApiError::new(
            StatusCode::CONFLICT,
            format!("The router refused it: {reason}"),
        ),
        AdminError::Unavailable(reason) => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, reason),
        AdminError::Limit(reason) => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, reason),
        AdminError::TooLarge(_) => ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That value is too large to send to apps: keep it under 64 KB once encoded.",
        ),
    }
}

pub(crate) async fn params(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<ParamsQuery>,
) -> ApiResult<ParamsBody> {
    let limit = query.limit.clamp(1, 5000);
    let mut params = Vec::new();
    let mut total = 0;
    for pattern in caller.within(&query.pattern)? {
        let (found, count) = state
            .router
            .params_starting(&pattern, &query.starts_with, limit)
            .map_err(admin_error)?;
        params.extend(found);
        total += count;
    }
    // Several namespaces' pages, merged.
    params.sort_by(|a, b| a.address.cmp(&b.address));
    params.truncate(limit);
    Ok(Json(ParamsBody {
        params: params.into_iter().map(Into::into).collect(),
        total,
    }))
}

#[derive(Deserialize)]
pub(crate) struct SetBody {
    address: String,
    value: serde_json::Value,
    /// Apply only while the stored revision is this one.
    #[serde(default)]
    if_revision: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct SetResult {
    revision: u64,
}

pub(crate) async fn set(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<SetBody>,
) -> ApiResult<SetResult> {
    caller.may(Action::Write)?;
    caller.may_address(&body.address)?;
    let shown = body.value.to_string();
    let revision = tokio::time::timeout(
        Duration::from_secs(10),
        state.router.set_if(
            &body.address,
            Value::from(body.value),
            &caller.user.name,
            body.if_revision,
        ),
    )
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "The router did not answer in time.",
        )
    })?
    .map_err(admin_error)?;
    state.accounts.audit.record(
        &caller.user.name,
        "set",
        &body.address,
        Some(shown.chars().take(200).collect()),
        Some(caller.ip.to_string()),
    );
    Ok(Json(SetResult { revision }))
}
