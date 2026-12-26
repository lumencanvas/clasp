//! A handle for operators: what is connected, what the router holds, and
//! the means to act on it, for an admin console or other tooling. Get one
//! with [`Router::admin`]; it is cheap to clone and stays valid while the
//! router serves.
//!
//! Every action goes the way a client's would: a value set here is
//! applied, journaled, delivered to this pod's subscribers, sent to other
//! pods and run through the rules, and a disconnected session is torn
//! down like one that timed out.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use clasp_core::state::UpdateError;
use clasp_core::{Address, SecurityMode, SetMessage, Value};
use dashmap::DashMap;

use super::teardown::{close_evicted, SharedHoldings};
use super::Router;
use super::SignalTransform;
use crate::bus_interest::BusInterest;
use crate::delivery::Deliverer;
use crate::session::{Peer, Session, SessionId};
use crate::state::RouterState;
use crate::subscription::SubscriptionManager;
use crate::write_path::{self, WriteRefused};

mod tap;
pub use tap::{Tap, TapOptions};

/// The feature a session made by [`RouterAdmin::tap`] lists, so tools can
/// tell it from a client.
pub const TAP_FEATURE: &str = "console-tap";

/// The error code a session closed by [`RouterAdmin::disconnect`] is sent.
pub const DISCONNECT_CODE: u16 = 503;

/// A connected session, as an operator sees it. The token itself is never
/// included.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub id: String,
    /// The name the client gave in its HELLO.
    pub name: String,
    pub features: Vec<String>,
    /// Who the token names (user, device or service), if it has a subject.
    pub subject: Option<String>,
    pub authenticated: bool,
    /// The scopes it holds, such as `write:/lumen/**`.
    pub scopes: Vec<String>,
    /// The transport and remote address, when recorded.
    pub peer: Option<Peer>,
    pub connected_for: Duration,
    pub idle_for: Duration,
    /// How many subscriptions it holds.
    pub subscriptions: usize,
    /// Messages dropped for it since it connected, because it fell behind.
    pub dropped: u64,
    pub token_expires_at: Option<SystemTime>,
    /// A session this router opened for itself, such as a signal tap.
    pub internal: bool,
}

/// One subscription of a session.
#[derive(Clone, Debug)]
pub struct SubscriptionInfo {
    pub id: u32,
    pub pattern: String,
    /// The signal types it asked for: empty means all.
    pub types: Vec<clasp_core::SignalType>,
}

/// A held value, as an operator sees it.
#[derive(Clone, Debug)]
pub struct ParamInfo {
    pub address: String,
    pub value: Value,
    pub revision: u64,
    /// The session id, or `console:<name>`, `rule:<id>`, of its last writer.
    pub writer: String,
    /// When it was last written, in microseconds since the Unix epoch.
    pub written_at_us: u64,
    /// The session holding its lock, if locked.
    pub lock_holder: Option<String>,
}

/// Counts for an overview.
#[derive(Clone, Debug)]
pub struct RouterStats {
    pub name: String,
    pub pod_id: String,
    pub security_mode: SecurityMode,
    pub sessions: usize,
    pub max_sessions: usize,
    pub subscriptions: usize,
    pub params: usize,
    /// Signals clients announced.
    pub signals: usize,
    /// Whether signals cross to other pods over a shared bus.
    pub clustered: bool,
}

/// Why an operator action was not carried out.
#[derive(Debug)]
pub enum AdminError {
    /// The address or pattern is not valid.
    InvalidAddress(String),
    /// The store refused the write: a lock, a full store, a conflict.
    Refused(UpdateError),
    /// A strict write could not be decided now.
    Unavailable(String),
    /// The router cannot take another subscription pattern now.
    Limit(String),
    /// The value does not fit in a frame, so it could not be delivered.
    TooLarge(String),
}

impl std::fmt::Display for AdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidAddress(reason) => write!(f, "invalid address: {reason}"),
            Self::Refused(error) => write!(f, "refused: {error}"),
            Self::Unavailable(reason) => write!(f, "unavailable: {reason}"),
            Self::Limit(reason) => write!(f, "{reason}"),
            Self::TooLarge(reason) => write!(f, "too large to send: {reason}"),
        }
    }
}

impl std::error::Error for AdminError {}

/// See the [module documentation](self).
#[derive(Clone)]
pub struct RouterAdmin {
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: Arc<SubscriptionManager>,
    state: Arc<RouterState>,
    bus: Arc<BusInterest>,
    holdings: SharedHoldings,
    deliverer: Deliverer,
    transforms: Option<Arc<dyn SignalTransform>>,
    name: String,
    pod_id: String,
    security_mode: SecurityMode,
    max_sessions: usize,
}

impl Router {
    /// A handle for operators. Take it after configuring the router, as
    /// with [`deliverer`](Self::deliverer).
    pub fn admin(&self) -> RouterAdmin {
        RouterAdmin {
            sessions: Arc::clone(&self.sessions),
            subscriptions: Arc::clone(&self.subscriptions),
            state: Arc::clone(&self.state),
            bus: Arc::clone(&self.bus_interest),
            holdings: self.shared_holdings(),
            deliverer: self.deliverer(),
            transforms: self.transforms.clone(),
            name: self.config.name.clone(),
            pod_id: self.pod_id.clone(),
            security_mode: self.config.security_mode,
            max_sessions: self.config.max_sessions,
        }
    }
}

impl RouterAdmin {
    /// Counts for an overview of this pod.
    pub fn stats(&self) -> RouterStats {
        RouterStats {
            name: self.name.clone(),
            pod_id: self.pod_id.clone(),
            security_mode: self.security_mode,
            sessions: self.sessions.len(),
            max_sessions: self.max_sessions,
            subscriptions: self.subscriptions.len(),
            params: self.state.len(),
            signals: self.state.signal_count(),
            clustered: self.bus.is_active(),
        }
    }

    /// Every session on this pod, longest connected first.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let mut all: Vec<SessionInfo> = self
            .sessions
            .iter()
            .map(|entry| self.info(entry.value()))
            .collect();
        all.sort_by_key(|a| std::cmp::Reverse(a.connected_for));
        all
    }

    /// One session on this pod.
    pub fn session(&self, id: &str) -> Option<SessionInfo> {
        self.sessions.get(id).map(|entry| self.info(entry.value()))
    }

    /// A session's subscriptions, by id.
    pub fn subscriptions_of(&self, id: &str) -> Vec<SubscriptionInfo> {
        let mut subscriptions: Vec<SubscriptionInfo> = self
            .subscriptions
            .of_session(&id.to_string())
            .into_iter()
            .map(|subscription| SubscriptionInfo {
                id: subscription.id,
                pattern: subscription.pattern.address().as_str().to_string(),
                types: subscription.types.into_iter().collect(),
            })
            .collect();
        subscriptions.sort_by_key(|subscription| subscription.id);
        subscriptions
    }

    /// Close a session on this pod: it is sent `reason` with code
    /// [`DISCONNECT_CODE`], released like one that timed out, and its
    /// connection closed. False if there is no such session. A client may
    /// connect again unless its token is revoked as well.
    pub async fn disconnect(&self, id: &str, reason: &str) -> bool {
        match self.holdings.get().teardown(&id.to_string()).await {
            Some(session) => {
                tracing::info!("Session {} disconnected by an operator: {}", id, reason);
                close_evicted(&session, DISCONNECT_CODE, reason.to_string()).await;
                true
            }
            None => false,
        }
    }

    /// The values held at addresses `pattern` matches, in address order,
    /// at most `limit` of them, and how many matched in all.
    pub fn params(
        &self,
        pattern: &str,
        limit: usize,
    ) -> Result<(Vec<ParamInfo>, usize), AdminError> {
        Address::parse(pattern).map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
        let mut matched = self.state.get_matching(pattern);
        let total = matched.len();
        matched.sort_by(|a, b| a.0.cmp(&b.0));
        let params = matched
            .into_iter()
            .take(limit)
            .map(|(address, state)| ParamInfo {
                address,
                value: state.value,
                revision: state.revision,
                writer: state.writer,
                written_at_us: state.timestamp,
                lock_holder: state.lock_holder,
            })
            .collect();
        Ok((params, total))
    }

    /// Set the value at `address` as `actor` (recorded as the writer
    /// `console:<actor>`), the way a client's SET is: the router's
    /// transforms apply, then it is stored, journaled, delivered, sent to
    /// other pods and run through the rules. The application's write rules
    /// do not apply; the console decides who may do this. Returns the
    /// revision it got.
    pub async fn set(&self, address: &str, value: Value, actor: &str) -> Result<u64, AdminError> {
        Address::parse(address).map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
        let set = SetMessage {
            address: address.to_string(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        };
        let set = write_path::transformed(self.transforms.as_ref(), &set).into_owned();
        // A client's SET arrives in a frame, so it always fits in one; a
        // console's value does not, and one too large would be stored but
        // never reach a subscriber or another pod.
        clasp_core::codec::encode(&clasp_core::Message::Set(set.clone()))
            .map_err(|e| AdminError::TooLarge(e.to_string()))?;
        let writer: SessionId = format!("console:{actor}");
        let bus = Some(self.bus.as_ref());
        match write_path::write_param(&set, &writer, None, bus, &self.deliverer).await {
            Ok((revision, frame)) => {
                write_path::after_param_write(&set, frame, &writer, bus, &self.deliverer).await;
                Ok(revision)
            }
            Err(WriteRefused::Update(error)) => Err(AdminError::Refused(error)),
            Err(WriteRefused::Unavailable(reason)) => Err(AdminError::Unavailable(reason)),
        }
    }

    fn info(&self, session: &Session) -> SessionInfo {
        SessionInfo {
            id: session.id.clone(),
            name: session.name.clone(),
            features: session.features.clone(),
            subject: session.subject.clone(),
            authenticated: session.authenticated,
            scopes: session.scopes().iter().map(|s| s.to_string()).collect(),
            peer: session.peer(),
            connected_for: session.created_at.elapsed(),
            idle_for: session.idle_duration(),
            subscriptions: session.subscriptions().len(),
            dropped: session.total_drops(),
            token_expires_at: session.token_expires_at(),
            internal: session.features.iter().any(|f| f == TAP_FEATURE),
        }
    }
}

#[cfg(test)]
#[path = "admin_tests.rs"]
mod tests;
