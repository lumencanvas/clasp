//! Session management

use bytes::Bytes;
use clasp_core::{Action, Message, Scope, SignalType, WelcomeMessage, PROTOCOL_VERSION};
use clasp_transport::TransportSender;
use parking_lot::RwLock;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use uuid::Uuid;

/// Session identifier
pub type SessionId = String;

/// Drop tracking configuration
const DROP_NOTIFICATION_THRESHOLD: u32 = 100; // Drops before notification
const DROP_WINDOW_SECONDS: u64 = 10; // Time window for counting drops
const DROP_NOTIFICATION_COOLDOWN_SECONDS: u64 = 10; // Min time between notifications

/// Number of dropped Event signals within one drop window that marks a consumer
/// as persistently slow and triggers a disconnect. Events are discrete triggers
/// that must not be silently lost, so a consumer shedding this many in a single
/// window is disconnected (with a reason) rather than leaking events forever; it
/// can reconnect and resync. Deliberately high so transient bursts do not trip
/// it. Conservative starting value; not yet configurable.
const EVENT_DROP_DISCONNECT_THRESHOLD: u32 = 1000;

/// Action the caller should take after recording a dropped message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropOutcome {
    /// Drop recorded; no further action.
    Silent,
    /// Notify the client that messages are being dropped (503 overflow).
    Notify,
    /// The consumer is persistently dropping Events; disconnect it. Returned at
    /// most once per session so the connection is torn down a single time.
    Disconnect,
}

/// Number of [`SignalType`] variants, sizing the per-type drop counter array.
const SIGNAL_TYPE_COUNT: usize = 5;

/// Stable index for a signal type into the per-type counter array.
///
/// Kept as an explicit match (not `as usize`) so reordering or extending the
/// `SignalType` enum cannot silently shift counters into the wrong bucket.
fn signal_index(signal: SignalType) -> usize {
    match signal {
        SignalType::Param => 0,
        SignalType::Event => 1,
        SignalType::Stream => 2,
        SignalType::Gesture => 3,
        SignalType::Timeline => 4,
    }
}

/// Lowercase metric label for a signal type, matching the `clasp_messages_total`
/// label convention. Only referenced when the `metrics` feature is enabled.
#[cfg(feature = "metrics")]
pub(crate) fn signal_label(signal: SignalType) -> &'static str {
    match signal {
        SignalType::Param => "param",
        SignalType::Event => "event",
        SignalType::Stream => "stream",
        SignalType::Gesture => "gesture",
        SignalType::Timeline => "timeline",
    }
}

/// A connected client session
pub struct Session {
    /// Unique session ID
    pub id: SessionId,
    /// Client name
    pub name: String,
    /// Client features
    pub features: Vec<String>,
    /// Transport sender for this session
    sender: Arc<dyn TransportSender>,
    /// Active subscriptions (subscription IDs)
    subscriptions: RwLock<HashSet<u32>>,
    /// Session creation time
    pub created_at: Instant,
    /// Last activity time
    pub last_activity: RwLock<Instant>,
    /// Is authenticated
    pub authenticated: bool,
    /// Permission token (if any)
    pub token: Option<String>,
    /// Subject identifier from token (user, device, or service ID)
    pub subject: Option<String>,
    /// Scopes granted to this session
    scopes: Vec<Scope>,
    /// When the session's token stops being valid, if it expires. The
    /// connection closes the session at this moment.
    token_expires_at: Option<SystemTime>,
    /// Messages received in the current second (for rate limiting)
    messages_this_second: AtomicU32,
    /// The second when the message count was last reset (Unix timestamp)
    last_rate_limit_second: AtomicU64,
    /// Dropped messages in the current window
    drops_in_window: AtomicU32,
    /// Start of the current drop counting window (Unix timestamp)
    drop_window_start: AtomicU64,
    /// Last time a drop notification was sent (Unix timestamp)
    last_drop_notification: AtomicU64,
    /// Total drops since session started
    total_drops: AtomicU64,
    /// Total drops since session started, partitioned by signal type. Indexed by
    /// [`signal_index`]. Used by drop diagnostics and the per-type drop policy.
    drops_by_type: [AtomicU64; SIGNAL_TYPE_COUNT],
    /// Dropped Event signals in the current drop window. Resets with the window
    /// and drives the slow-consumer disconnect escalation.
    event_drops_in_window: AtomicU32,
    /// Set once a disconnect has been initiated for this session so the teardown
    /// is triggered a single time even as more drops arrive concurrently.
    disconnect_initiated: AtomicBool,
    /// Signalled when the router evicts this session (idle timeout) so the
    /// connection task that owns it stops, even if the peer never answers the
    /// transport close.
    evicted: tokio::sync::Notify,
    /// Set for a session created by the HELLO path once the router has
    /// claimed it in the presence store. The heartbeat refreshes only these
    /// sessions, and teardown unregisters only these, so MQTT and OSC adapter
    /// sessions (which are not addressable by session id from another pod)
    /// never appear in the store.
    presence_tracked: AtomicBool,
    /// When the idle sweep last sent this session a liveness probe. The probe
    /// is unanswered for as long as `last_activity` is not later than this.
    idle_probe: parking_lot::Mutex<Option<Instant>>,
    /// Resumable subscriptions and their catch-up buffer.
    resume: parking_lot::Mutex<crate::event_log::ResumeState>,
    /// Whether this session is a federation peer (advertised "federation" feature in HELLO)
    #[cfg(feature = "federation")]
    federation_peer: bool,
    /// Federation peer's router ID (from HELLO name or DeclareNamespaces origin)
    #[cfg(feature = "federation")]
    federation_router_id: parking_lot::RwLock<Option<String>>,
    /// Namespace patterns declared by this federation peer
    #[cfg(feature = "federation")]
    federation_namespaces: parking_lot::RwLock<Vec<String>>,
}

/// No-op transport sender for test sessions.
#[doc(hidden)]
struct StubSender;

#[async_trait::async_trait]
impl TransportSender for StubSender {
    async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn is_connected(&self) -> bool {
        false
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

impl Session {
    /// Create a minimal session for unit tests. Uses a no-op transport sender.
    #[doc(hidden)]
    pub fn stub(subject: Option<String>) -> Self {
        let mut s = Self::new(Arc::new(StubSender), "test-stub".to_string(), vec![]);
        s.subject = subject;
        s
    }

    /// Create a federation peer session for unit tests.
    #[doc(hidden)]
    #[cfg(feature = "federation")]
    pub fn stub_federation(name: &str) -> Self {
        Self::new(
            Arc::new(StubSender),
            name.to_string(),
            vec!["federation".to_string()],
        )
    }

    /// Create a new session
    pub fn new(sender: Arc<dyn TransportSender>, name: String, features: Vec<String>) -> Self {
        let now = Instant::now();
        #[cfg(feature = "federation")]
        let is_federation_peer = features.iter().any(|f| f == "federation");
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            features,
            sender,
            subscriptions: RwLock::new(HashSet::new()),
            created_at: now,
            last_activity: RwLock::new(now),
            authenticated: false,
            token: None,
            subject: None,
            scopes: Vec::new(),
            token_expires_at: None,
            messages_this_second: AtomicU32::new(0),
            last_rate_limit_second: AtomicU64::new(0),
            drops_in_window: AtomicU32::new(0),
            drop_window_start: AtomicU64::new(0),
            last_drop_notification: AtomicU64::new(0),
            total_drops: AtomicU64::new(0),
            drops_by_type: std::array::from_fn(|_| AtomicU64::new(0)),
            event_drops_in_window: AtomicU32::new(0),
            disconnect_initiated: AtomicBool::new(false),
            evicted: tokio::sync::Notify::new(),
            presence_tracked: AtomicBool::new(false),
            idle_probe: parking_lot::Mutex::new(None),
            resume: parking_lot::Mutex::new(Default::default()),
            #[cfg(feature = "federation")]
            federation_peer: is_federation_peer,
            #[cfg(feature = "federation")]
            federation_router_id: parking_lot::RwLock::new(None),
            #[cfg(feature = "federation")]
            federation_namespaces: parking_lot::RwLock::new(Vec::new()),
        }
    }

    /// Resumable subscriptions and their catch-up buffer.
    pub(crate) fn resume_state(
        &self,
    ) -> parking_lot::MutexGuard<'_, crate::event_log::ResumeState> {
        self.resume.lock()
    }

    /// Mark the session as being disconnected. True for the first caller
    /// only, so a teardown starts once.
    pub(crate) fn begin_disconnect(&self) -> bool {
        !self.disconnect_initiated.swap(true, Ordering::Relaxed)
    }

    /// Set authentication info from a validated token
    pub fn set_authenticated(
        &mut self,
        token: String,
        subject: Option<String>,
        scopes: Vec<Scope>,
    ) {
        self.authenticated = true;
        self.token = Some(token);
        self.subject = subject;
        self.scopes = scopes;
    }

    /// Check if this session has permission for the given action on the given address
    pub fn has_scope(&self, action: Action, address: &str) -> bool {
        // Unauthenticated sessions in open mode have no scope restrictions
        // (handled by router based on SecurityMode)
        if self.scopes.is_empty() && !self.authenticated {
            return true;
        }
        self.scopes
            .iter()
            .any(|scope| scope.allows(action, address))
    }

    /// Check if this session may write a `signal` to `address`: a SET is a
    /// param, a PUBLISH has the signal type it declares (event if none).
    /// Unlike `has_scope(Action::Write, ...)`, this honors write scopes that
    /// are limited to signal types.
    pub fn has_write_scope(&self, address: &str, signal: SignalType) -> bool {
        if self.scopes.is_empty() && !self.authenticated {
            return true;
        }
        self.scopes
            .iter()
            .any(|scope| scope.allows_write(address, signal))
    }

    /// Check if this session has a read or admin scope for the given address.
    ///
    /// Unlike `has_scope(Action::Read, ...)`, this does NOT match write scopes
    /// (which normally imply read via `Action::Write.allows(Action::Read)`), so
    /// a write-only scope does not let a client read what it may only write.
    /// Admin covers read. For a pattern use
    /// [`may_read_pattern`](Self::may_read_pattern).
    pub fn has_strict_read_scope(&self, address: &str) -> bool {
        if self.scopes.is_empty() && !self.authenticated {
            return true;
        }
        self.scopes.iter().any(|scope| {
            matches!(scope.action(), Action::Read | Action::Admin)
                && scope.allows(Action::Read, address)
        })
    }

    /// [`has_strict_read_scope`](Self::has_strict_read_scope) for a pattern:
    /// a read or admin scope must cover every address `pattern` can match
    /// (`Scope::allows_pattern`). Use it for SUBSCRIBE and the
    /// other requests that name a pattern, so `read:/a/*` does not let a
    /// client subscribe to `/a/**`.
    pub fn may_read_pattern(&self, pattern: &str) -> bool {
        if self.scopes.is_empty() && !self.authenticated {
            return true;
        }
        self.scopes.iter().any(|scope| {
            matches!(scope.action(), Action::Read | Action::Admin)
                && scope.allows_pattern(Action::Read, pattern)
        })
    }

    /// Get the scopes for this session
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    /// Record when the session's token expires. The router closes the
    /// session with error 302 at that moment, so a session never outlives
    /// its token.
    pub fn set_token_expiry(&mut self, expires_at: Option<SystemTime>) {
        self.token_expires_at = expires_at;
    }

    /// When the session's token expires, if it does.
    pub fn token_expires_at(&self) -> Option<SystemTime> {
        self.token_expires_at
    }

    /// Send a message to this session
    pub async fn send(&self, data: Bytes) -> Result<(), clasp_transport::TransportError> {
        self.sender.send(data).await?;
        *self.last_activity.write() = Instant::now();
        Ok(())
    }

    /// Try to send a message without blocking (for broadcasts)
    /// Returns Ok if sent or queued, Err if buffer is full
    pub fn try_send(&self, data: Bytes) -> Result<(), clasp_transport::TransportError> {
        self.sender.try_send(data)?;
        *self.last_activity.write() = Instant::now();
        Ok(())
    }

    /// Try to send without blocking, applying a per-message drop policy when the
    /// outbound queue is full. Returns the `PushOutcome` so the caller can
    /// account for any dropped or coalesced message. `key` is the coalesce key
    /// (a parameter address) used only by `DropPolicy::Coalesce`.
    pub fn try_send_classified(
        &self,
        data: Bytes,
        policy: clasp_transport::DropPolicy,
        key: Option<Arc<str>>,
    ) -> Result<clasp_transport::PushOutcome, clasp_transport::TransportError> {
        let outcome = self.sender.try_send_classified(data, policy, key)?;
        *self.last_activity.write() = Instant::now();
        Ok(outcome)
    }

    /// Send a Clasp message
    pub async fn send_message(&self, message: &Message) -> Result<(), clasp_core::Error> {
        let data = clasp_core::codec::encode(message)?;
        self.send(data)
            .await
            .map_err(|e| clasp_core::Error::ConnectionError(e.to_string()))?;
        Ok(())
    }

    /// Create welcome message for this session
    pub fn welcome_message(&self, server_name: &str, server_features: &[String]) -> Message {
        Message::Welcome(WelcomeMessage {
            version: PROTOCOL_VERSION,
            session: self.id.clone(),
            name: server_name.to_string(),
            features: server_features.to_vec(),
            time: clasp_core::time::now(),
            token: None,
        })
    }

    /// Add a subscription
    pub fn add_subscription(&self, id: u32) {
        self.subscriptions.write().insert(id);
    }

    /// Remove a subscription
    pub fn remove_subscription(&self, id: u32) -> bool {
        self.subscriptions.write().remove(&id)
    }

    /// Get all subscription IDs
    pub fn subscriptions(&self) -> Vec<u32> {
        self.subscriptions.read().iter().cloned().collect()
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        self.sender.is_connected()
    }

    /// Close the transport for this session. Queues a transport-level close so
    /// the client observes a clean shutdown; the connection's read loop then
    /// tears down and removes the session. Used to disconnect a persistently
    /// slow consumer.
    pub async fn close(&self) -> Result<(), clasp_transport::TransportError> {
        self.sender.close().await
    }

    /// Tell the connection task that owns this session to stop. The signal is
    /// retained if the task is not waiting at this moment, so it is seen at
    /// the task's next wait.
    pub(crate) fn evict(&self) {
        self.evicted.notify_one();
    }

    /// Resolves once [`evict`](Self::evict) has been called. Awaited by the
    /// session's single connection task.
    pub(crate) async fn evicted(&self) {
        self.evicted.notified().await
    }

    /// Mark this session as one the router keeps in the presence store.
    pub(crate) fn track_presence(&self) {
        self.presence_tracked.store(true, Ordering::Relaxed);
    }

    /// Clear the presence mark and return whether it was set, so the entry
    /// is unregistered by exactly one of the paths that can end a session.
    pub(crate) fn take_presence_tracked(&self) -> bool {
        self.presence_tracked.swap(false, Ordering::Relaxed)
    }

    /// Whether the router keeps this session in the presence store.
    pub(crate) fn is_presence_tracked(&self) -> bool {
        self.presence_tracked.load(Ordering::Relaxed)
    }

    /// Ask an idle client whether it is still there by sending it a PING.
    ///
    /// Unlike every other send this does not count as activity, or the probe
    /// would itself make the session look alive. Any later activity (the
    /// client's PONG, or anything else it sends) answers the probe.
    pub(crate) fn send_idle_probe(&self) {
        let Ok(ping) = clasp_core::codec::encode(&Message::Ping) else {
            return;
        };
        *self.idle_probe.lock() = Some(Instant::now());
        // A failed send leaves the probe unanswered, which is the right
        // outcome for a connection that cannot be written to.
        let _ = self.sender.try_send(ping);
        // Clients older than the CLASP PING reply (Rust clasp-client 4.5 and
        // earlier, the WASM client) ignore it, but their WebSocket stack
        // answers a WebSocket ping by itself.
        self.sender.send_keepalive();
    }

    /// Whether the idle sweep has probed this session and nothing has
    /// happened on it since.
    pub(crate) fn idle_probe_unanswered(&self) -> bool {
        match *self.idle_probe.lock() {
            Some(probed_at) => self.last_seen() <= probed_at,
            None => false,
        }
    }

    /// The later of the last CLASP activity and the last time the transport
    /// received anything, which includes replies to a transport keepalive.
    fn last_seen(&self) -> Instant {
        let activity = *self.last_activity.read();
        match self.sender.last_received() {
            Some(received) if received > activity => received,
            _ => activity,
        }
    }

    /// Touch to update last activity
    pub fn touch(&self) {
        *self.last_activity.write() = Instant::now();
    }

    /// Get idle duration
    pub fn idle_duration(&self) -> std::time::Duration {
        self.last_seen().elapsed()
    }

    /// Check and increment rate limit counter
    /// Returns true if within rate limit, false if exceeded
    pub fn check_rate_limit(&self, max_per_second: u32) -> bool {
        if max_per_second == 0 {
            return true; // No rate limiting
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let last_second = self.last_rate_limit_second.load(Ordering::Relaxed);

        if now != last_second {
            // New second, reset counter
            self.messages_this_second.store(1, Ordering::Relaxed);
            self.last_rate_limit_second.store(now, Ordering::Relaxed);
            true
        } else {
            // Same second, increment and check
            let count = self.messages_this_second.fetch_add(1, Ordering::Relaxed) + 1;
            count <= max_per_second
        }
    }

    /// Get current message count for this second
    pub fn messages_per_second(&self) -> u32 {
        self.messages_this_second.load(Ordering::Relaxed)
    }

    /// Record a dropped message and say whether the client should be sent a
    /// drop notification. The 4.5 form, kept for callers of it: the drop is
    /// counted as a Param. [`record_drop_of`](Self::record_drop_of) records
    /// the signal type and can also ask for a disconnect.
    pub fn record_drop(&self) -> bool {
        matches!(self.record_drop_of(SignalType::Param), DropOutcome::Notify)
    }

    /// Record a dropped message of the given signal type and decide what the
    /// caller should do about it: nothing, send a 503 overflow notification, or
    /// disconnect a persistently slow Event consumer.
    pub fn record_drop_of(&self, signal: SignalType) -> DropOutcome {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Increment total drops, both overall and per signal type.
        self.total_drops.fetch_add(1, Ordering::Relaxed);
        self.drops_by_type[signal_index(signal)].fetch_add(1, Ordering::Relaxed);
        let is_event = matches!(signal, SignalType::Event);

        // Check if we're in a new window.
        let window_start = self.drop_window_start.load(Ordering::Relaxed);
        if now >= window_start + DROP_WINDOW_SECONDS {
            // New window: reset the all-type and Event-specific counters.
            self.drops_in_window.store(1, Ordering::Relaxed);
            self.event_drops_in_window
                .store(u32::from(is_event), Ordering::Relaxed);
            self.drop_window_start.store(now, Ordering::Relaxed);
            return DropOutcome::Silent; // First drop in new window.
        }

        // Same window: increment the all-type counter, and the Event counter
        // when this drop is an Event.
        let drops = self.drops_in_window.fetch_add(1, Ordering::Relaxed) + 1;
        let event_drops = if is_event {
            self.event_drops_in_window.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            self.event_drops_in_window.load(Ordering::Relaxed)
        };

        // Escalate a persistently slow Event consumer to a disconnect rather
        // than silently leaking events. Trigger the teardown at most once.
        if is_event
            && event_drops >= EVENT_DROP_DISCONNECT_THRESHOLD
            && !self.disconnect_initiated.swap(true, Ordering::Relaxed)
        {
            return DropOutcome::Disconnect;
        }

        // Otherwise notify the client of overflow, subject to threshold and
        // cooldown.
        if drops >= DROP_NOTIFICATION_THRESHOLD {
            let last_notification = self.last_drop_notification.load(Ordering::Relaxed);
            if now >= last_notification + DROP_NOTIFICATION_COOLDOWN_SECONDS {
                self.last_drop_notification.store(now, Ordering::Relaxed);
                return DropOutcome::Notify;
            }
        }

        DropOutcome::Silent
    }

    /// Get the total number of dropped messages for this session
    pub fn total_drops(&self) -> u64 {
        self.total_drops.load(Ordering::Relaxed)
    }

    /// Get the drops in the current window
    pub fn drops_in_window(&self) -> u32 {
        self.drops_in_window.load(Ordering::Relaxed)
    }

    /// Get the total number of dropped messages of the given signal type.
    pub fn drops_by_type(&self, signal: SignalType) -> u64 {
        self.drops_by_type[signal_index(signal)].load(Ordering::Relaxed)
    }

    /// Check if this session is a federation peer
    #[cfg(feature = "federation")]
    pub fn is_federation_peer(&self) -> bool {
        self.federation_peer
    }

    /// Get the federation router ID (if set)
    #[cfg(feature = "federation")]
    pub fn federation_router_id(&self) -> Option<String> {
        self.federation_router_id.read().clone()
    }

    /// Set the federation router ID
    #[cfg(feature = "federation")]
    pub fn set_federation_router_id(&self, id: String) {
        *self.federation_router_id.write() = Some(id);
    }

    /// Get the federation namespace patterns
    #[cfg(feature = "federation")]
    pub fn federation_namespaces(&self) -> Vec<String> {
        self.federation_namespaces.read().clone()
    }

    /// Set the federation namespace patterns
    #[cfg(feature = "federation")]
    pub fn set_federation_namespaces(&self, patterns: Vec<String>) {
        *self.federation_namespaces.write() = patterns;
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("features", &self.features)
            .field("authenticated", &self.authenticated)
            .field("subject", &self.subject)
            .field("scopes", &self.scopes.len())
            .finish()
    }
}

/// Sleep until a token's expiry, or forever for a token that does not
/// expire. An expiry already past resolves at once; one too far away to fit
/// in a timer never resolves.
pub(crate) async fn sleep_until_token_expiry(expires_at: Option<SystemTime>) {
    let deadline = expires_at.and_then(|at| {
        let left = at
            .duration_since(SystemTime::now())
            .unwrap_or(std::time::Duration::ZERO);
        tokio::time::Instant::now().checked_add(left)
    });
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with(scopes: &str) -> Session {
        let mut session = Session::stub(None);
        session.set_authenticated(
            "token".to_string(),
            None,
            clasp_core::security::parse_scopes(scopes).unwrap(),
        );
        session
    }

    /// SUBSCRIBE needs read or admin: admin covers read, write does not.
    #[test]
    fn admin_may_subscribe_and_write_may_not() {
        assert!(session_with("admin:/**").has_strict_read_scope("/a/b"));
        assert!(session_with("read:/a/**").has_strict_read_scope("/a/b"));
        assert!(!session_with("write:/a/**").has_strict_read_scope("/a/b"));
        assert!(!session_with("admin:/x/**").has_strict_read_scope("/a/b"));
    }

    /// A pattern must be covered by a read or admin scope, not merely match
    /// it as an address would.
    #[test]
    fn a_pattern_needs_a_read_scope_that_covers_it() {
        assert!(session_with("read:/a/**").may_read_pattern("/a/**"));
        assert!(session_with("read:/a/*").may_read_pattern("/a/*"));
        assert!(!session_with("read:/a/*").may_read_pattern("/a/**"));
        assert!(!session_with("read:/a/*/c").may_read_pattern("/a/**/c"));
        assert!(!session_with("write:/a/**").may_read_pattern("/a/*"));
        assert!(session_with("admin:/**").may_read_pattern("/**"));
        assert!(!session_with("admin:/*").may_read_pattern("/**"));
        let mut open = Session::stub(None);
        open.set_authenticated("token".to_string(), None, Vec::new());
        assert!(!open.may_read_pattern("/a"), "authenticated with no scopes");
        assert!(Session::stub(None).may_read_pattern("/**"), "open mode");
    }

    #[test]
    fn record_drop_partitions_by_signal_type() {
        let session = Session::stub(None);

        for _ in 0..3 {
            session.record_drop_of(SignalType::Event);
        }
        for _ in 0..2 {
            session.record_drop_of(SignalType::Param);
        }
        session.record_drop_of(SignalType::Stream);

        assert_eq!(session.drops_by_type(SignalType::Event), 3);
        assert_eq!(session.drops_by_type(SignalType::Param), 2);
        assert_eq!(session.drops_by_type(SignalType::Stream), 1);
        assert_eq!(session.drops_by_type(SignalType::Gesture), 0);
        assert_eq!(session.drops_by_type(SignalType::Timeline), 0);

        // The per-type counters must sum to the overall total.
        assert_eq!(session.total_drops(), 6);
    }

    #[test]
    fn persistent_event_drops_escalate_to_disconnect() {
        let session = Session::stub(None);

        // Below the threshold, an Event consumer is never disconnected.
        for _ in 0..(EVENT_DROP_DISCONNECT_THRESHOLD - 1) {
            assert!(!matches!(
                session.record_drop_of(SignalType::Event),
                DropOutcome::Disconnect
            ));
        }

        // Crossing the threshold within one window escalates to disconnect.
        assert!(matches!(
            session.record_drop_of(SignalType::Event),
            DropOutcome::Disconnect
        ));

        // Disconnect is initiated only once; further drops do not re-trigger it.
        assert!(!matches!(
            session.record_drop_of(SignalType::Event),
            DropOutcome::Disconnect
        ));
    }

    #[test]
    fn non_event_drops_never_disconnect() {
        // Streams, gestures, and timelines drop silently and must never trigger
        // a disconnect no matter how many are shed.
        for signal in [
            SignalType::Param,
            SignalType::Stream,
            SignalType::Gesture,
            SignalType::Timeline,
        ] {
            let session = Session::stub(None);
            for _ in 0..(EVENT_DROP_DISCONNECT_THRESHOLD + 10) {
                assert!(!matches!(
                    session.record_drop_of(signal),
                    DropOutcome::Disconnect
                ));
            }
        }
    }
}
