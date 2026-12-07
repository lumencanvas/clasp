//! Main router implementation
//!
//! The router is transport-agnostic - it can accept connections from any transport
//! that implements the `TransportServer` trait (WebSocket, QUIC, TCP, etc.).
//!
//! # Transport Support
//!
//! - **WebSocket** (default): Works everywhere, including browsers and DO App Platform
//! - **QUIC**: High-performance for native apps. Requires UDP - NOT supported on DO App Platform
//! - **TCP**: Simple fallback, works everywhere
//!
//! # Example
//!
//! ```no_run
//! use clasp_router::{Router, RouterConfig};
//!
//! #[tokio::main]
//! async fn main() {
//!     let router = Router::new(RouterConfig::default());
//!
//!     // WebSocket (most common)
//!     router.serve_websocket("0.0.0.0:7330").await.unwrap();
//!
//!     // Or use any TransportServer implementation
//!     // router.serve_on(my_custom_server).await.unwrap();
//! }
//! ```

use clasp_core::{
    codec, CpskValidator, ErrorMessage, Message, SecurityMode, SignalType, TokenValidator,
    ValidationResult,
};
#[cfg(feature = "rules")]
use clasp_core::{PublishMessage, SetMessage};

#[cfg(feature = "journal")]
use clasp_journal::Journal;
#[cfg(feature = "rules")]
use clasp_rules::RulesEngine;
use clasp_transport::{TransportEvent, TransportReceiver, TransportSender, TransportServer};
use dashmap::DashMap;
use parking_lot::RwLock;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{debug, error, info, warn, Instrument};

#[cfg(feature = "websocket")]
use clasp_transport::WebSocketServer;

#[cfg(feature = "quic")]
use clasp_transport::{QuicConfig, QuicTransport};

use crate::{
    error::{Result, RouterError},
    gesture::GestureRegistry,
    handlers,
    p2p::P2PCapabilities,
    presence::SessionPresence,
    session::{Session, SessionId},
    state::{RouterState, RouterStateConfig},
    subscription::SubscriptionManager,
};
use std::time::Duration;

/// Application-specific write validation callback.
///
/// Called after scope checks but before `state.apply_set()` for SET operations,
/// and before broadcast for PUBLISH operations. Allows the application to enforce
/// semantic authorization rules (e.g., "only room creators can modify admin paths").
pub trait WriteValidator: Send + Sync {
    /// Validate a write operation.
    ///
    /// - `address`: the CLASP address being written to
    /// - `value`: the value being written
    /// - `session`: the session performing the write
    /// - `state`: the current router state (for looking up existing values)
    ///
    /// Returns `Ok(())` to allow the write, or `Err(message)` to reject it.
    fn validate_write(
        &self,
        address: &str,
        value: &clasp_core::Value,
        session: &Session,
        state: &RouterState,
    ) -> std::result::Result<(), String>;
}

/// Application-specific snapshot filtering callback.
///
/// Called before sending the initial SNAPSHOT after WELCOME, and before sending
/// subscription snapshots. Allows the application to strip sensitive fields
/// or restrict visibility of certain paths.
pub trait SnapshotFilter: Send + Sync {
    /// Filter a snapshot before delivery to a session.
    ///
    /// - `params`: the snapshot parameters to filter
    /// - `session`: the session receiving the snapshot
    /// - `state`: the current router state
    ///
    /// Returns the filtered list of parameters.
    fn filter_snapshot(
        &self,
        params: Vec<clasp_core::ParamValue>,
        session: &Session,
        state: &RouterState,
    ) -> Vec<clasp_core::ParamValue>;
}

/// Signal transform applied to SET values before storage.
///
/// Transforms are matched by address pattern and applied in order.
/// Used by LensVM to run WASM transforms on the router's hot path.
pub trait SignalTransform: Send + Sync {
    /// Transform a value for the given address. Return None to pass through unchanged.
    fn transform(&self, address: &str, value: &clasp_core::Value) -> Option<clasp_core::Value>;
}

/// Timeout for clients to complete the handshake (send Hello message)
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default period of the token recheck, see [`Router::with_token_recheck`].
pub const DEFAULT_TOKEN_RECHECK_INTERVAL: Duration = Duration::from_secs(15);

/// Transport configuration for multi-transport serving.
///
/// Use with `Router::serve_multi()` to run multiple transports simultaneously.
#[derive(Debug, Clone)]
pub enum TransportConfig {
    /// WebSocket transport (default, works everywhere)
    #[cfg(feature = "websocket")]
    WebSocket {
        /// Listen address, e.g., "0.0.0.0:7330"
        addr: String,
    },

    /// QUIC transport (high-performance, requires UDP)
    ///
    /// **WARNING**: Not supported on DigitalOcean App Platform or most PaaS.
    /// Use a VPS/Droplet for QUIC support.
    #[cfg(feature = "quic")]
    Quic {
        /// Listen address
        addr: SocketAddr,
        /// TLS certificate (DER format)
        cert: Vec<u8>,
        /// TLS private key (DER format)
        key: Vec<u8>,
    },
}

/// Multi-protocol server configuration.
///
/// Configure which protocols the router should accept connections on.
/// All configured protocols share the same router state.
///
/// # Example
///
/// ```no_run
/// use clasp_router::{Router, MultiProtocolConfig};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let router = Router::default();
/// let config = MultiProtocolConfig {
///     websocket_addr: Some("0.0.0.0:7330".into()),
///     #[cfg(feature = "mqtt-server")]
///     mqtt: None,
///     #[cfg(feature = "osc-server")]
///     osc: None,
///     ..Default::default()
/// };
/// router.serve_all(config).await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default)]
pub struct MultiProtocolConfig {
    /// WebSocket listen address (e.g., "0.0.0.0:7330")
    #[cfg(feature = "websocket")]
    pub websocket_addr: Option<String>,

    /// QUIC configuration
    #[cfg(feature = "quic")]
    pub quic: Option<QuicServerConfig>,

    /// MQTT server configuration
    #[cfg(feature = "mqtt-server")]
    pub mqtt: Option<crate::adapters::MqttServerConfig>,

    /// OSC server configuration
    #[cfg(feature = "osc-server")]
    pub osc: Option<crate::adapters::OscServerConfig>,
}

/// QUIC server configuration
#[cfg(feature = "quic")]
#[derive(Debug, Clone)]
pub struct QuicServerConfig {
    /// Listen address
    pub addr: SocketAddr,
    /// TLS certificate (DER format)
    pub cert: Vec<u8>,
    /// TLS private key (DER format)
    pub key: Vec<u8>,
}

/// Router configuration
#[derive(Debug, Clone)]
pub struct RouterConfig {
    /// Server name
    pub name: String,
    /// Supported features
    pub features: Vec<String>,
    /// Maximum concurrent sessions (0 = unlimited). A connection past the
    /// limit is closed before its handshake.
    pub max_sessions: usize,
    /// Session idle timeout in seconds (0 disables it). A session with no
    /// traffic in either direction for this long is sent a CLASP PING and,
    /// where the transport has one, a transport keepalive (a WebSocket ping,
    /// which any WebSocket stack answers by itself). If nothing comes back by
    /// the next sweep, the session is torn down with ERROR 502 and its
    /// connection closed, so the client can reconnect.
    pub session_timeout: u64,
    /// Security mode (Open or Authenticated)
    pub security_mode: SecurityMode,
    /// Maximum subscriptions per session (0 = unlimited). A SUBSCRIBE past
    /// the limit is answered with ERROR 429.
    pub max_subscriptions_per_session: usize,
    /// Enable gesture move coalescing (reduces bandwidth for high-frequency touch input)
    pub gesture_coalescing: bool,
    /// Gesture move coalesce interval in milliseconds (default: 16ms = 60fps)
    pub gesture_coalesce_interval_ms: u64,
    /// Maximum messages per second per client (0 = unlimited)
    pub max_messages_per_second: u32,
    /// Enable rate limiting
    pub rate_limiting_enabled: bool,
    /// State store configuration (TTL, limits)
    pub state_config: RouterStateConfig,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            name: "Clasp Router".to_string(),
            features: vec![
                "param".to_string(),
                "event".to_string(),
                "stream".to_string(),
                "timeline".to_string(),
                "gesture".to_string(),
            ],
            max_sessions: 100,
            session_timeout: 300,
            security_mode: SecurityMode::Open,
            max_subscriptions_per_session: 1000, // 0 = unlimited
            gesture_coalescing: true,
            gesture_coalesce_interval_ms: 16,
            max_messages_per_second: 1000, // 1000 msgs/sec default
            rate_limiting_enabled: true,
            state_config: RouterStateConfig::default(), // 1 hour TTL by default
        }
    }
}

/// Builder for RouterConfig
#[derive(Debug, Clone, Default)]
pub struct RouterConfigBuilder {
    config: RouterConfig,
}

impl RouterConfigBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.config.name = name.into();
        self
    }

    pub fn max_sessions(mut self, max: usize) -> Self {
        self.config.max_sessions = max;
        self
    }

    pub fn session_timeout(mut self, secs: u64) -> Self {
        self.config.session_timeout = secs;
        self
    }

    pub fn security_mode(mut self, mode: SecurityMode) -> Self {
        self.config.security_mode = mode;
        self
    }

    pub fn gesture_coalescing(mut self, enabled: bool) -> Self {
        self.config.gesture_coalescing = enabled;
        self
    }

    pub fn gesture_coalesce_interval_ms(mut self, ms: u64) -> Self {
        self.config.gesture_coalesce_interval_ms = ms;
        self
    }

    /// Maximum subscriptions per session (0 = unlimited).
    pub fn max_subscriptions_per_session(mut self, max: usize) -> Self {
        self.config.max_subscriptions_per_session = max;
        self
    }

    /// Per-session message rate limit, enforced when rate limiting is on.
    pub fn max_messages_per_second(mut self, max: u32) -> Self {
        self.config.max_messages_per_second = max;
        self
    }

    /// Turn per-session rate limiting on or off.
    pub fn rate_limiting_enabled(mut self, enabled: bool) -> Self {
        self.config.rate_limiting_enabled = enabled;
        self
    }

    pub fn build(self) -> RouterConfig {
        self.config
    }
}

/// Bookkeeping for the router's background maintenance tasks (session
/// cleanup, gesture flush, state cleanup).
///
/// One instance is shared by a router and every internal clone of it, so the
/// tasks are started once per logical router no matter how many transports
/// serve it.
#[derive(Default)]
struct BackgroundTasks {
    /// Set while the current run's tasks have been started. Cleared by
    /// `stop()` so a later serve starts a fresh set.
    started: std::sync::atomic::AtomicBool,
    /// Number of background tasks currently running.
    alive: std::sync::atomic::AtomicUsize,
}

/// Held by a background task for its whole life so `BackgroundTasks::alive`
/// tracks it however the task ends.
struct BackgroundTaskGuard(Arc<BackgroundTasks>);

impl BackgroundTaskGuard {
    fn new(tasks: &Arc<BackgroundTasks>) -> Self {
        tasks
            .alive
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(Arc::clone(tasks))
    }
}

impl Drop for BackgroundTaskGuard {
    fn drop(&mut self) {
        self.0
            .alive
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The inbound half of a cross-pod signal bus, shared by a router and its
/// internal clones.
type BusInbound = Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<clasp_bus::InboundSignal>>>;

/// Reports how the bus inbound task ended.
///
/// The task marks a clean end itself (the router stopped or was dropped). Any
/// other end leaves the pod deaf to the bus, so it is logged as an error: a
/// panic that escaped the per-signal guard, or the bus closing the channel.
/// A task dropped unfinished without a panic was cancelled by its runtime
/// shutting down, which is not a fault.
struct InboundExitGuard {
    clean: bool,
}

impl Drop for InboundExitGuard {
    fn drop(&mut self) {
        if self.clean {
            debug!("Signal bus inbound task stopped");
        } else if std::thread::panicking() {
            error!(
                "Signal bus inbound task panicked outside signal delivery; this pod no longer \
                 receives cross-pod signals until it is served again"
            );
        } else {
            debug!("Signal bus inbound task cancelled");
        }
    }
}

/// Clasp router
pub struct Router {
    config: RouterConfig,
    /// Identity of this process incarnation in the cluster. See
    /// [`Router::pod_id`].
    pod_id: String,
    /// Active sessions
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    /// Subscription manager
    subscriptions: Arc<SubscriptionManager>,
    /// Global state
    state: Arc<RouterState>,
    /// Running flag
    running: Arc<RwLock<bool>>,
    /// Broadcast shutdown signal. Sending `true` wakes the accept loop and every
    /// connection read loop so they exit promptly instead of staying parked in
    /// `accept()`/`recv()` until the next network event. Wrapped in an `Arc` so
    /// `clone_internal` shares one sender across all transport tasks.
    shutdown: Arc<tokio::sync::watch::Sender<bool>>,
    /// Token validator (None = always reject in authenticated mode)
    token_validator: Option<Arc<dyn TokenValidator>>,
    /// P2P capabilities tracker
    p2p_capabilities: Arc<P2PCapabilities>,
    /// Gesture registry for move coalescing
    gesture_registry: Option<Arc<GestureRegistry>>,
    /// Application-specific write validator
    write_validator: Option<Arc<dyn WriteValidator>>,
    /// Application-specific snapshot filter
    snapshot_filter: Option<Arc<dyn SnapshotFilter>>,
    /// Signal transform pipeline for SET values
    transforms: Option<Arc<dyn SignalTransform>>,
    /// Cross-pod signal bus plus its subject-interest reference counts.
    /// Defaults to the in-process `LocalSignalBus` (a no-op), so a single node
    /// behaves exactly as before; `with_signal_bus` swaps in a real backend
    /// (NATS) for the symmetric cluster.
    bus_interest: Arc<crate::bus_interest::BusInterest>,
    /// Receiver for signals arriving from the cross-pod bus, set by
    /// `with_signal_bus`. The inbound task started at serve time holds the
    /// lock for as long as it runs and releases it when it ends, so a later
    /// serve can pick the same receiver up again. Shared across
    /// `clone_internal`. `None` on the default in-process bus.
    bus_inbound: Option<BusInbound>,
    /// Session presence: the store recording which pod owns each session,
    /// this pod's mailbox subscription state and the direct-delivery miss
    /// counter. Defaults to the no-op store, which disables all of it.
    /// Shared across `clone_internal`.
    presence: Arc<SessionPresence>,
    /// How often the presence heartbeat refreshes this pod's sessions.
    presence_heartbeat: Duration,
    /// Event log for resumable subscriptions, if replay is configured.
    event_log: Option<Arc<crate::event_log::EventLog>>,
    /// How often every session's token is validated again, so a revoked
    /// token stops being served. Zero turns the recheck off.
    token_recheck: Duration,
    /// Start-once guard and live count for the background maintenance tasks,
    /// shared across `clone_internal`.
    background: Arc<BackgroundTasks>,
    /// Rules engine for server-side automation
    #[cfg(feature = "rules")]
    rules_engine: Option<Arc<parking_lot::Mutex<RulesEngine>>>,
}

impl Router {
    /// Create a new router with the given configuration
    pub fn new(config: RouterConfig) -> Self {
        let gesture_registry = if config.gesture_coalescing {
            Some(Arc::new(GestureRegistry::new(Duration::from_millis(
                config.gesture_coalesce_interval_ms,
            ))))
        } else {
            None
        };

        let state = Arc::new(RouterState::with_config(config.state_config.clone()));

        let (shutdown, _) = tokio::sync::watch::channel(false);
        let pod_id = uuid::Uuid::new_v4().to_string();
        let presence = Arc::new(SessionPresence::noop(&pod_id));

        Self {
            config,
            pod_id,
            sessions: Arc::new(DashMap::new()),
            subscriptions: Arc::new(SubscriptionManager::new()),
            state,
            running: Arc::new(RwLock::new(false)),
            shutdown: Arc::new(shutdown),
            token_validator: None,
            p2p_capabilities: Arc::new(P2PCapabilities::new()),
            gesture_registry,
            write_validator: None,
            snapshot_filter: None,
            transforms: None,
            bus_interest: Arc::new(crate::bus_interest::BusInterest::new(Arc::new(
                clasp_bus::LocalSignalBus::new(),
            ))),
            bus_inbound: None,
            presence,
            presence_heartbeat: clasp_presence::DEFAULT_HEARTBEAT_INTERVAL,
            event_log: None,
            token_recheck: DEFAULT_TOKEN_RECHECK_INTERVAL,
            background: Arc::new(BackgroundTasks::default()),
            #[cfg(feature = "rules")]
            rules_engine: None,
        }
    }

    /// Set this router's pod id, replacing the generated default.
    ///
    /// See [`pod_id`](Self::pod_id) for the two rules the value must satisfy:
    /// it must equal the origin given to the signal bus, and it must be unique
    /// per process start.
    pub fn with_pod_id(mut self, pod_id: impl Into<String>) -> Self {
        self.pod_id = pod_id.into();
        // Presence entries and the mailbox subject carry the pod id.
        self.presence = Arc::new(self.presence.with_pod_id(&self.pod_id));
        self
    }

    /// The pod id: the identity of this process incarnation in a cluster.
    ///
    /// `Router::new` generates a random UUID v4. A single node never needs to
    /// change it. In a cluster two rules apply:
    ///
    /// - It must equal the origin passed to the signal bus constructor (for
    ///   NATS, the `origin` argument of `NatsSignalBus::connect`). Other pods
    ///   see that origin as `InboundSignal::origin` and treat it as this pod's
    ///   identity, so the two must be the same string. The usual pattern is to
    ///   build the router first and connect the bus with `router.pod_id()`, or
    ///   to choose one id and give it to both.
    /// - It must be unique per process start. A restarted pod must not reuse
    ///   the id of its previous incarnation. Peers key per-origin bookkeeping
    ///   (such as duplicate suppression of bus messages, whose sequence numbers
    ///   restart from zero in a new process) on this id, so a reused id makes
    ///   them mistake the new process for the old one and drop its signals. Do
    ///   not derive it from a stable hostname or StatefulSet ordinal alone; add
    ///   a per-start random or time component, or keep the generated default.
    pub fn pod_id(&self) -> &str {
        &self.pod_id
    }

    /// Create a router with a token validator for authenticated mode
    pub fn with_validator<V: TokenValidator + 'static>(mut self, validator: V) -> Self {
        self.token_validator = Some(Arc::new(validator));
        self
    }

    /// Set the token validator
    pub fn set_validator<V: TokenValidator + 'static>(&mut self, validator: V) {
        self.token_validator = Some(Arc::new(validator));
    }

    /// Set the write validator for application-specific authorization
    pub fn set_write_validator<V: WriteValidator + 'static>(&mut self, validator: V) {
        self.write_validator = Some(Arc::new(validator));
    }

    /// Set the write validator from a pre-wrapped `Arc` (for library embedding).
    pub fn set_write_validator_arc(&mut self, validator: Arc<dyn WriteValidator>) {
        self.write_validator = Some(validator);
    }

    /// Set the snapshot filter for application-specific data redaction
    pub fn set_snapshot_filter<F: SnapshotFilter + 'static>(&mut self, filter: F) {
        self.snapshot_filter = Some(Arc::new(filter));
    }

    /// Set the snapshot filter from a pre-wrapped `Arc` (for library embedding).
    pub fn set_snapshot_filter_arc(&mut self, filter: Arc<dyn SnapshotFilter>) {
        self.snapshot_filter = Some(filter);
    }

    /// Add a signal transform pipeline for processing SET values.
    ///
    /// Transforms run after write validation and before state storage.
    /// Used by LensVM to apply WASM transforms on the router's hot path.
    pub fn with_transforms(mut self, transforms: Arc<dyn SignalTransform>) -> Self {
        self.transforms = Some(transforms);
        self
    }

    /// Use a cross-pod signal bus (e.g. NATS) for real-time signal delivery
    /// between router pods, replacing the in-process default.
    ///
    /// `inbound` is the receiver returned alongside the bus by its constructor
    /// (e.g. `NatsSignalBus::connect`). The bus origin must be this router's
    /// [`pod_id`](Self::pod_id).
    ///
    /// This only stores the bus and the receiver. The task that fans received
    /// signals out to local subscribers (via the normal delivery path, without
    /// re-publishing) is one of the router's background tasks: it starts when
    /// the router is first served and reads the state the router has then. So
    /// this builder composes with the state-replacing builders (`with_journal`,
    /// `with_defra_state`) in any order, and needs no runtime. Signals that
    /// arrive before the router is served wait in the bus's bounded channel.
    pub fn with_signal_bus(
        mut self,
        bus: Arc<dyn clasp_bus::SignalBus>,
        inbound: tokio::sync::mpsc::Receiver<clasp_bus::InboundSignal>,
    ) -> Self {
        let max_subjects = self.bus_interest.max_subjects();
        let state_sync = self.bus_interest.state_sync_enabled();
        self.bus_interest = Arc::new(crate::bus_interest::BusInterest::new(bus));
        self.bus_interest.set_max_subjects(max_subjects);
        self.bus_interest.set_state_sync(state_sync);
        self.bus_inbound = Some(Arc::new(tokio::sync::Mutex::new(inbound)));
        self
    }

    /// Whether a pod that starts to need a bus subject asks the other pods
    /// for the Param values under it (on by default; no effect without a
    /// bus).
    ///
    /// The bus only carries a write to the pods that had interest when it
    /// was made, so with in-memory state a client subscribing on a pod that
    /// had none would miss values written earlier on other pods. With this
    /// on, the pod fetches them when it first subscribes the subject, and
    /// the client gets them as SETs right after its snapshot. Turn it off
    /// when every pod reads one shared store (`with_defra_state`), where
    /// there is nothing to fetch.
    pub fn with_bus_state_sync(self, enabled: bool) -> Self {
        self.bus_interest.set_state_sync(enabled);
        self
    }

    /// Cap the distinct signal-bus subjects this pod subscribes to (0, the
    /// default, is unlimited). Each distinct subscription pattern costs the
    /// pod one or two NATS subscriptions; clients that subscribe to many
    /// distinct patterns can grow that without bound. Past the cap, a
    /// SUBSCRIBE that needs a subject the pod does not hold yet gets ERROR
    /// 429; patterns already covered still work. No effect without a bus.
    pub fn with_bus_subject_limit(self, max: usize) -> Self {
        self.bus_interest.set_max_subjects(max);
        self
    }

    /// Record this router's sessions in a shared presence store, so other
    /// pods can find which pod holds a session.
    ///
    /// With a store configured the router claims each session it accepts
    /// through HELLO under its [`pod_id`](Self::pod_id), refreshes all of them
    /// from one heartbeat task (see
    /// [`with_presence_heartbeat`](Self::with_presence_heartbeat)), and removes
    /// each entry when its session ends. A session the store reports as owned
    /// by another pod is evicted locally: the newest registration wins. MQTT
    /// and OSC adapter sessions are not recorded.
    ///
    /// Cluster direct routing needs both this and a cross-pod bus
    /// ([`with_signal_bus`](Self::with_signal_bus)). When both are set the
    /// router subscribes its own mailbox subject at serve time, before it
    /// accepts a connection, and a P2P signal for a session on another pod is
    /// forwarded to that pod's mailbox instead of failing with 404. Delivery
    /// is at most once: the forward is not acknowledged, so a signal sent to a
    /// pod that has crashed is lost without an error until that pod's entries
    /// pass the store TTL, after which the sender gets 404 again.
    ///
    /// Presence is advisory. A store error never drops a connection: it is
    /// logged and the heartbeat tries again.
    ///
    /// This only stores the handle. Nothing is spawned and the store is not
    /// called until the router is served. The default is
    /// [`NoopPresence`](clasp_presence::NoopPresence), which turns all of the
    /// above off.
    pub fn with_presence(mut self, store: Arc<dyn clasp_presence::PresenceStore>) -> Self {
        self.presence = Arc::new(SessionPresence::new(store, &self.pod_id));
        self
    }

    /// Log the Events published to some addresses, so subscriptions that ask
    /// for `resume` get them with a sequence number and can catch up on what
    /// they missed after a reconnect. See [`EventLog`](crate::EventLog).
    ///
    /// A log made with [`EventLog::new`](crate::EventLog::new) is in this
    /// router's memory, so it only serves a single node: serving fails if a
    /// cross-pod bus is configured as well. A cluster uses
    /// `EventLog::shared` (feature `nats`), which every pod reads.
    pub fn with_event_log(mut self, log: Arc<crate::event_log::EventLog>) -> Self {
        self.event_log = Some(log);
        self
    }

    /// Check the event log before serving, and note where a shared log's
    /// stream is so this pod's consumer starts there.
    ///
    /// The in-memory event log numbers events per router, so its cursors mean
    /// nothing on another pod. It is refused in a cluster.
    async fn prepare_event_log(&self) -> Result<()> {
        let Some(log) = self.event_log.as_ref() else {
            return Ok(());
        };
        if !log.is_shared() && self.bus_interest.is_active() {
            return Err(RouterError::Config(
                "the in-memory event log serves a single router; it cannot be used with a cross-pod signal bus"
                    .to_string(),
            ));
        }
        #[cfg(feature = "nats")]
        if let Some(shared) = log.as_shared() {
            shared
                .open()
                .await
                .map_err(|e| RouterError::Config(format!("event log: {e}")))?;
        }
        Ok(())
    }

    /// Set how often the presence heartbeat refreshes this pod's sessions.
    ///
    /// Keep it at half the store TTL or less, so one missed heartbeat does not
    /// expire a live session. The default is
    /// [`DEFAULT_HEARTBEAT_INTERVAL`](clasp_presence::DEFAULT_HEARTBEAT_INTERVAL),
    /// which pairs with the default TTL. A zero interval is raised to one
    /// millisecond. Has no effect without
    /// [`with_presence`](Self::with_presence).
    pub fn with_presence_heartbeat(mut self, interval: Duration) -> Self {
        self.presence_heartbeat = interval
            .max(Duration::from_millis(1))
            .min(Duration::from_secs(365 * 24 * 3600));
        self
    }

    /// Set how often the router validates every session's token again.
    ///
    /// Scopes are granted at HELLO. Without a recheck, a token revoked
    /// afterwards (for example with [`CpskValidator::revoke`]) keeps its
    /// session, subscriptions and writes until the client disconnects. Each
    /// pass runs the token through the validator again and closes the
    /// session if the token is gone, invalid or expired (errors 300 and 302),
    /// or if it now grants different scopes (error 301; the client
    /// reconnects to pick them up). A token's own expiry does not wait for a
    /// pass: the session closes at that moment.
    ///
    /// Only runs in authenticated mode with a validator. The default is
    /// [`DEFAULT_TOKEN_RECHECK_INTERVAL`]. Zero turns the recheck off.
    pub fn with_token_recheck(mut self, interval: Duration) -> Self {
        self.token_recheck = interval;
        self
    }

    /// How many direct frames arrived in this pod's mailbox for a session it
    /// does not hold, since the router was built.
    ///
    /// A miss means the sender acted on presence that was out of date: the
    /// target disconnected between the lookup and the delivery, or its entry
    /// had not yet expired. The frame is dropped and never forwarded again. A
    /// steady count is normal churn; a climbing one points at stale entries.
    pub fn direct_delivery_misses(&self) -> u64 {
        self.presence.direct_misses()
    }

    /// Create a router with a journal for state persistence.
    ///
    /// The journal records all state mutations, enabling crash recovery
    /// and REPLAY message support.
    #[cfg(feature = "journal")]
    pub fn with_journal(mut self, journal: Arc<dyn Journal>) -> Self {
        // Set the journal on the existing state so a previously configured
        // parameter backend (e.g. `with_defra_state`) is preserved. At builder
        // time the state Arc is unshared; fall back to rebuilding only if it has
        // already been shared (which would drop a non-default backend).
        match Arc::get_mut(&mut self.state) {
            Some(state) => state.set_journal(journal),
            None => {
                let mut state = RouterState::with_config(self.config.state_config.clone());
                state.set_journal(journal);
                self.state = Arc::new(state);
            }
        }
        self
    }

    /// Create a router whose parameter state is durable, backed by DefraDB.
    ///
    /// Connects to DefraDB at `defra_url`, provisions the schema, preloads the
    /// cached parameter state (so a restarted node reloads its state), and
    /// starts the background write-back worker. This replaces the default
    /// in-memory parameter store; sessions, subscriptions, and routing are
    /// unchanged. A journal configured by `with_journal` is carried forward, so
    /// the two builders compose in either order. Available with the
    /// `defra-state` feature.
    #[cfg(feature = "defra-state")]
    pub async fn with_defra_state(
        mut self,
        defra_url: &str,
        defra_config: clasp_state_defra::DefraStateConfig,
    ) -> crate::Result<Self> {
        let backend = crate::state_defra::DefraStateBackend::new(defra_url, defra_config)
            .await
            .map_err(|e| crate::RouterError::State(e.to_string()))?;
        // `mut` is only used when the journal feature carries a journal forward.
        #[cfg_attr(not(feature = "journal"), allow(unused_mut))]
        let mut state = RouterState::with_backend(
            crate::state_backend::ParamBackend::Defra(Box::new(backend)),
            self.config.state_config.clone(),
        );
        // Carry a previously configured journal forward across the rebuild.
        #[cfg(feature = "journal")]
        if let Some(journal) = self.state.journal().cloned() {
            state.set_journal(journal);
        }
        self.state = Arc::new(state);
        Ok(self)
    }

    /// Create a router with a rules engine for server-side automation.
    ///
    /// Rules are evaluated after SET and PUBLISH operations, allowing
    /// automatic responses like "when motion detected, turn on lights".
    #[cfg(feature = "rules")]
    pub fn with_rules(mut self, engine: RulesEngine) -> Self {
        self.rules_engine = Some(Arc::new(parking_lot::Mutex::new(engine)));
        self
    }

    /// Get the rules engine interval rules for spawning timer tasks.
    #[cfg(feature = "rules")]
    pub fn rules_engine(&self) -> Option<&Arc<parking_lot::Mutex<RulesEngine>>> {
        self.rules_engine.as_ref()
    }

    /// Get a reference to the CPSK validator if one is configured
    /// This allows adding tokens at runtime
    pub fn cpsk_validator(&self) -> Option<&CpskValidator> {
        self.token_validator
            .as_ref()
            .and_then(|v| v.as_any().downcast_ref::<CpskValidator>())
    }

    /// Get the security mode
    pub fn security_mode(&self) -> SecurityMode {
        self.config.security_mode
    }

    // =========================================================================
    // Transport-Agnostic Methods
    // =========================================================================

    /// Serve using any TransportServer implementation.
    ///
    /// This is the core method that all transport-specific methods use internally.
    /// Use this when you have a custom transport or want full control.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::Router;
    /// use clasp_transport::WebSocketServer;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// let server = WebSocketServer::bind("0.0.0.0:7330").await?;
    /// router.serve_on(server).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_on<S>(&self, mut server: S) -> Result<()>
    where
        S: TransportServer + 'static,
        S::Sender: 'static,
        S::Receiver: 'static,
    {
        self.prepare_event_log().await?;
        // The mailbox has to exist before the first session is registered in
        // the presence store, or a peer could look a session up and publish
        // to a subject nobody receives yet. A no-op unless both a cross-pod
        // bus and a presence store are configured.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        // Likewise the late-joiner state subjects, before the first client
        // subscription can send a request. A no-op without a cross-pod bus.
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        info!("Router accepting connections");
        *self.running.write() = true;

        // Subscribe before starting the background tasks. Each task takes its
        // own subscription as it is started, so a `stop()` that lands right
        // after and ends those tasks is seen by this accept loop too. With
        // the order reversed, the loop could miss that signal and keep
        // accepting connections with no background tasks behind it.
        let mut shutdown_rx = self.shutdown.subscribe();
        self.ensure_background_tasks();

        while *self.running.read() {
            let (sender, receiver, addr) = tokio::select! {
                _ = shutdown_rx.changed() => {
                    info!("Router shutting down, no longer accepting connections");
                    break;
                }
                accepted = server.accept() => match accepted {
                    Ok(conn) => conn,
                    Err(e) => {
                        warn!("Accept error: {}", e);
                        continue;
                    }
                },
            };

            // Enforce max_sessions limit
            let current_sessions = self.sessions.len();
            if self.config.max_sessions > 0 && current_sessions >= self.config.max_sessions {
                warn!(
                    "Rejecting connection from {}: max sessions reached ({}/{})",
                    addr, current_sessions, self.config.max_sessions
                );
                // Connection will be closed when sender/receiver are dropped
                continue;
            }

            info!("New connection from {}", addr);
            #[cfg(feature = "metrics")]
            metrics::gauge!("clasp_sessions_active").increment(1.0);
            self.handle_connection(Arc::new(sender), receiver, addr);
        }

        Ok(())
    }

    /// Start the background maintenance tasks for this router, unless they
    /// are already running.
    ///
    /// Every serve entry point calls this after setting `running`. The guard
    /// is shared with every internal clone, so however many transports serve
    /// one logical router (`serve_all`, `serve_multi`, or several direct serve
    /// calls) exactly one of each task runs. `stop()` ends the tasks and
    /// clears the guard, so serving again starts a fresh set.
    fn ensure_background_tasks(&self) {
        if self
            .background
            .started
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }

        // Cluster revisions, if a cross-pod signal bus is configured: local
        // Param writes then mint wall-clock revisions stamped with this pod's
        // id, so pods can order each other's writes. Resolved here, at serve
        // time, so it reaches the state and the pod id the router ends up
        // with, whatever order the builders ran in. A mode already set for
        // this pod id is kept.
        if self.bus_interest.is_active()
            && self.state.cluster_origin().as_deref() != Some(self.pod_id.as_str())
        {
            self.state.enable_cluster_revisions(&self.pod_id);
        }

        // Session cleanup, if a timeout is configured.
        if self.config.session_timeout > 0 {
            self.start_session_cleanup_task();
        }

        // Gesture flush, if coalescing is enabled.
        if let Some(ref registry) = self.gesture_registry {
            self.start_gesture_flush_task(Arc::clone(registry));
        }

        // State cleanup (removes stale params and signals).
        self.start_state_cleanup_task();

        // Cross-pod inbound fan-out, if a signal bus is configured.
        if let Some(ref inbound) = self.bus_inbound {
            self.start_bus_inbound_task(Arc::clone(inbound));
        }

        // Delivery from a shared event log.
        #[cfg(feature = "nats")]
        if self.event_log.as_ref().is_some_and(|log| log.is_shared()) {
            self.start_event_log_task();
        }

        // Presence heartbeat, if a presence store is configured.
        if self.presence.is_enabled() {
            self.start_presence_heartbeat_task();
        }

        // Token recheck, if sessions are authenticated.
        if self.config.security_mode == SecurityMode::Authenticated && !self.token_recheck.is_zero()
        {
            if let Some(ref validator) = self.token_validator {
                self.start_token_recheck_task(Arc::clone(validator));
            }
        }
    }

    /// Start the task that validates every session's token again each
    /// `token_recheck` period and closes the sessions whose token no longer
    /// holds. See [`with_token_recheck`](Self::with_token_recheck).
    fn start_token_recheck_task(&self, validator: Arc<dyn TokenValidator>) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        // A period too long for the timer is as good as never.
        let period = self.token_recheck.min(Duration::from_secs(365 * 24 * 3600));
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut strikes = std::collections::HashMap::new();

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                revalidate_session_tokens(
                    &validator,
                    &sessions,
                    &subscriptions,
                    &bus_interest,
                    &p2p_capabilities,
                    &presence,
                    &mut strikes,
                )
                .await;
            }

            debug!("Token recheck task stopped");
        });
    }

    /// Start the one task that keeps this pod's presence entries alive.
    ///
    /// Each tick it refreshes every HELLO session in a single store call. The
    /// store answers with the sessions another pod has since registered, and
    /// those are evicted here: the newest registration wins. A failed
    /// heartbeat is logged once per failure streak and retried on the next
    /// tick; the task only ends with the router.
    fn start_presence_heartbeat_task(&self) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        let period = self.presence_heartbeat;
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            // Sessions are registered as they connect, so the first refresh
            // is due one period from now.
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut failing = false;

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                // A store call that hangs must not hold the task past a
                // shutdown, so the pass is abandoned when the router stops.
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = presence_heartbeat_pass(
                        &presence,
                        &sessions,
                        &subscriptions,
                        &bus_interest,
                        &p2p_capabilities,
                        &mut failing,
                    ) => {}
                }
            }

            debug!("Presence heartbeat task stopped");
        });
    }

    /// Start the background task that fans signals received from the
    /// cross-pod bus out to local subscribers.
    ///
    /// Started here, at serve time, and not by `with_signal_bus`, so it holds
    /// the state the router actually serves: a builder that replaces
    /// `self.state` after the bus was configured cannot leave this task
    /// applying remote SETs to an orphaned state.
    fn start_bus_inbound_task(&self, inbound: BusInbound) {
        let state = Arc::clone(&self.state);
        let subscriptions = Arc::clone(&self.subscriptions);
        let sessions = Arc::clone(&self.sessions);
        let presence = Arc::clone(&self.presence);
        let bus_interest = Arc::clone(&self.bus_interest);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut exit = InboundExitGuard { clean: false };

            // The task of a previous run (ended by `stop()`) may still be
            // letting go of the receiver; wait for it rather than give up.
            let mut inbound = tokio::select! {
                biased;
                _ = shutdown_rx.changed() => {
                    exit.clean = true;
                    return;
                }
                guard = inbound.lock() => guard,
            };

            loop {
                let signal = tokio::select! {
                    biased;
                    // Router stopped (signalled) or dropped (sender gone and
                    // `changed` errors): end and release the receiver.
                    _ = shutdown_rx.changed() => {
                        exit.clean = true;
                        break;
                    }
                    signal = inbound.recv() => signal,
                };
                let Some(signal) = signal else {
                    // Every sender is gone, so the bus dropped its side while
                    // the router is still serving. Nothing more can arrive.
                    error!(
                        "Signal bus inbound channel closed while the router is serving; this \
                         pod no longer receives cross-pod signals"
                    );
                    exit.clean = true;
                    break;
                };

                // A panic while delivering one signal must cost that signal
                // only. Left to unwind it would end this task and leave the
                // pod deaf to the bus until restart. Delivery is synchronous
                // and the state it touches (DashMap, parking_lot locks) does
                // not poison, so carrying on after a caught panic is sound.
                // This needs an unwinding build: with `panic = "abort"` the
                // process ends at the panic instead.
                //
                // A mailbox subject carries a frame for one session and goes
                // to that session only. It never reaches the address fan-out.
                // State requests and replies are pod-to-pod traffic for
                // late-joiner state (see `state_sync`).
                let delivered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if clasp_bus::is_delivery_subject(&signal.subject) {
                        handlers::deliver_direct(&signal, &sessions, &presence)
                    } else if clasp_bus::is_state_request_subject(&signal.subject) {
                        crate::state_sync::respond(&signal, &state, &bus_interest)
                    } else if clasp_bus::is_state_reply_subject(&signal.subject) {
                        crate::state_sync::apply(&signal, &state, &subscriptions, &sessions)
                    } else {
                        handlers::deliver_inbound(&signal, &state, &subscriptions, &sessions)
                    }
                }));
                if let Err(panic) = delivered {
                    let reason = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "non-string panic payload".to_string());
                    error!(
                        subject = %signal.subject,
                        origin = %signal.origin,
                        "Panic while delivering a cross-pod signal; the signal is dropped and \
                         the inbound task continues: {}",
                        reason
                    );
                }
            }
        });
    }

    /// Start the task that delivers what this pod's consumer reads from the
    /// shared event log to the pod's subscribers. If the consumer fails it is
    /// opened again after the last event delivered, so none is skipped.
    #[cfg(feature = "nats")]
    fn start_event_log_task(&self) {
        use futures::StreamExt;

        let Some(log) = self.event_log.clone() else {
            return;
        };
        let subscriptions = Arc::clone(&self.subscriptions);
        let sessions = Arc::clone(&self.sessions);
        let alive = BackgroundTaskGuard::new(&self.background);
        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let Some(shared) = log.as_shared() else {
                return;
            };
            loop {
                let opened = tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => return,
                    opened = shared.live() => opened,
                };
                match opened {
                    Ok(stream) => {
                        let mut stream = std::pin::pin!(stream);
                        loop {
                            let entry = tokio::select! {
                                biased;
                                _ = shutdown_rx.changed() => return,
                                entry = stream.next() => entry,
                            };
                            match entry {
                                Some(Ok(entry)) => handlers::deliver_shared(
                                    shared,
                                    &entry,
                                    &subscriptions,
                                    &sessions,
                                ),
                                Some(Err(e)) => {
                                    warn!("Event log consumer error: {}", e);
                                    break;
                                }
                                None => break,
                            }
                        }
                    }
                    Err(e) => error!("Could not open the event log consumer: {}", e),
                }
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        });
    }

    /// Start background task to flush stale gesture moves
    fn start_gesture_flush_task(&self, registry: Arc<GestureRegistry>) {
        // Skip gesture flush task if coalescing is disabled (interval is 0)
        if self.config.gesture_coalesce_interval_ms == 0 {
            return;
        }

        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let running = Arc::clone(&self.running);
        let flush_interval = Duration::from_millis(self.config.gesture_coalesce_interval_ms);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut ticker = tokio::time::interval(flush_interval);

            loop {
                // Exit as soon as the router stops or is dropped (the sender
                // is gone and `changed` errors), not at the next tick.
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                // Flush any stale buffered moves
                let to_flush = registry.flush_stale();
                for pub_msg in to_flush {
                    let msg = Message::Publish(pub_msg.clone());
                    let subscribers =
                        subscriptions.find_subscribers(&pub_msg.address, Some(SignalType::Gesture));

                    if let Ok(bytes) = codec::encode(&msg) {
                        for sub_session_id in subscribers {
                            if let Some(sub_session) = sessions.get(&sub_session_id) {
                                crate::handlers::try_send_with_drop_tracking_sync(
                                    sub_session.value(),
                                    bytes.clone(),
                                    &sub_session_id,
                                    SignalType::Gesture,
                                    None,
                                );
                            }
                        }

                        // Cross-pod: forward the coalesced move to interested
                        // pods, matching the inline Forward path in publish.rs.
                        // Skipped on the default in-process bus.
                        if bus_interest.is_active() {
                            bus_interest.publish(&pub_msg.address, bytes).await;
                        }
                    }
                }

                // Cleanup very old gestures (> 5 minutes with no end)
                registry.cleanup_stale(Duration::from_secs(300));
            }

            debug!("Gesture flush task stopped");
        });
    }

    /// Start background task to clean up timed-out sessions
    fn start_session_cleanup_task(&self) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        let timeout_secs = self.config.session_timeout;
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let check_interval = std::time::Duration::from_secs(timeout_secs / 4)
                .max(std::time::Duration::from_secs(10));
            let timeout = std::time::Duration::from_secs(timeout_secs);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(check_interval) => {}
                }

                if !*running.read() {
                    break;
                }

                evict_idle_sessions(
                    timeout,
                    &sessions,
                    &subscriptions,
                    &bus_interest,
                    &p2p_capabilities,
                    &presence,
                )
                .await;
            }

            debug!("Session cleanup task stopped");
        });
    }

    /// Start background task to clean up stale state entries
    fn start_state_cleanup_task(&self) {
        let state = Arc::clone(&self.state);
        let running = Arc::clone(&self.running);
        #[cfg(feature = "metrics")]
        let sessions = Arc::clone(&self.sessions);
        #[cfg(feature = "metrics")]
        let subscriptions = Arc::clone(&self.subscriptions);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            // Clean up every 60 seconds
            let cleanup_interval = std::time::Duration::from_secs(60);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(cleanup_interval) => {}
                }

                if !*running.read() {
                    break;
                }

                // Run cleanup on state store
                let (params_removed, signals_removed) = state.cleanup_stale();

                if params_removed > 0 || signals_removed > 0 {
                    debug!(
                        "State cleanup: removed {} stale params, {} stale signals",
                        params_removed, signals_removed
                    );
                }

                // Update absolute gauge values periodically
                #[cfg(feature = "metrics")]
                {
                    metrics::gauge!("clasp_state_params_active").set(state.len() as f64);
                    metrics::gauge!("clasp_sessions_active").set(sessions.len() as f64);
                    metrics::gauge!("clasp_subscriptions_active").set(subscriptions.len() as f64);
                }
            }

            debug!("State cleanup task stopped");
        });
    }

    // =========================================================================
    // WebSocket Transport
    // =========================================================================

    /// Start the router on WebSocket (default, recommended).
    ///
    /// WebSocket is the universal baseline transport:
    /// - Works in browsers
    /// - Works on all hosting platforms (including DO App Platform)
    /// - Easy firewall/proxy traversal
    ///
    /// Default port: 7330
    #[cfg(feature = "websocket")]
    pub async fn serve_websocket(&self, addr: &str) -> Result<()> {
        let server = WebSocketServer::bind(addr).await?;
        info!("WebSocket server listening on {}", addr);
        self.serve_on(server).await
    }

    /// Backward-compatible alias for `serve_websocket`.
    #[cfg(feature = "websocket")]
    pub async fn serve(&self, addr: &str) -> Result<()> {
        self.serve_websocket(addr).await
    }

    // =========================================================================
    // QUIC Transport (feature-gated)
    // =========================================================================

    /// Start the router on QUIC.
    ///
    /// QUIC is ideal for native applications:
    /// - 0-RTT connection establishment
    /// - Connection migration (mobile networks)
    /// - Built-in encryption (TLS 1.3)
    /// - Lower latency than WebSocket
    ///
    /// **WARNING**: QUIC requires UDP, which is NOT supported on:
    /// - DigitalOcean App Platform
    /// - Many PaaS providers
    /// - Some corporate firewalls
    ///
    /// Use a VPS/Droplet for QUIC support.
    ///
    /// Default port: 7331 (to avoid conflict with WebSocket on 7330)
    #[cfg(feature = "quic")]
    pub async fn serve_quic(
        &self,
        addr: SocketAddr,
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
    ) -> Result<()> {
        let server = QuicTransport::new_server(addr, cert_der, key_der)
            .map_err(|e| RouterError::Transport(e))?;
        info!("QUIC server listening on {}", addr);
        self.serve_quic_transport(server).await
    }

    /// Internal: Serve using a QuicTransport server.
    ///
    /// QUIC has a different accept pattern (connection then stream),
    /// so we need special handling.
    #[cfg(feature = "quic")]
    async fn serve_quic_transport(&self, server: QuicTransport) -> Result<()> {
        self.prepare_event_log().await?;
        // Mailbox and state subjects before the first connection, as in
        // `serve_on`.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        *self.running.write() = true;

        // A QUIC-only server needs the gesture flush and cleanup tasks too.
        // Subscribe to shutdown first, for the reason given in `serve_on`.
        let mut shutdown_rx = self.shutdown.subscribe();
        self.ensure_background_tasks();

        while *self.running.read() {
            let connection = tokio::select! {
                _ = shutdown_rx.changed() => {
                    info!("Router shutting down, no longer accepting QUIC connections");
                    break;
                }
                accepted = server.accept() => match accepted {
                    Ok(conn) => conn,
                    Err(e) => {
                        error!("QUIC accept error: {}", e);
                        continue;
                    }
                },
            };

            let addr = connection.remote_address();
            info!("QUIC connection from {}", addr);

            // Accept bidirectional stream for CLASP protocol
            match connection.accept_bi().await {
                Ok((sender, receiver)) => {
                    self.handle_connection(Arc::new(sender), receiver, addr);
                }
                Err(e) => {
                    error!("QUIC stream accept error: {}", e);
                }
            }
        }

        Ok(())
    }

    // =========================================================================
    // Multi-Transport Support
    // =========================================================================

    /// Serve on multiple transports simultaneously.
    ///
    /// All transports share the same router state, so a client connected via
    /// WebSocket can communicate with a client connected via QUIC.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::{Router, TransportConfig};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// router.serve_multi(vec![
    ///     TransportConfig::WebSocket { addr: "0.0.0.0:7330".into() },
    ///     // QUIC requires feature and UDP support
    ///     // TransportConfig::Quic { addr: "0.0.0.0:7331".parse()?, cert, key },
    /// ]).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_multi(&self, transports: Vec<TransportConfig>) -> Result<()> {
        use futures::future::try_join_all;

        if transports.is_empty() {
            return Err(RouterError::Config("No transports configured".into()));
        }

        let mut handles = vec![];

        for config in transports {
            let router = self.clone_internal();
            let handle = tokio::spawn(async move {
                match config {
                    #[cfg(feature = "websocket")]
                    TransportConfig::WebSocket { addr } => router.serve_websocket(&addr).await,
                    #[cfg(feature = "quic")]
                    TransportConfig::Quic { addr, cert, key } => {
                        router.serve_quic(addr, cert, key).await
                    }
                    #[allow(unreachable_patterns)]
                    _ => Err(RouterError::Config(
                        "Transport not enabled at compile time".into(),
                    )),
                }
            });
            handles.push(handle);
        }

        // Wait for all transports (or first error)
        let results = try_join_all(handles)
            .await
            .map_err(|e| RouterError::Config(format!("Transport task failed: {}", e)))?;

        // Check for errors from any transport
        for result in results {
            result?;
        }

        Ok(())
    }

    /// Serve all configured protocols simultaneously.
    ///
    /// This is the recommended way to run a multi-protocol CLASP server.
    /// All protocols share the same router state, so clients connected via
    /// different protocols can communicate seamlessly.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use clasp_router::{Router, MultiProtocolConfig};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let router = Router::default();
    /// let config = MultiProtocolConfig {
    ///     websocket_addr: Some("0.0.0.0:7330".into()),
    ///     ..Default::default()
    /// };
    /// router.serve_all(config).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_all(&self, config: MultiProtocolConfig) -> Result<()> {
        use futures::future::select_all;

        // The pod's own bus subjects, before an MQTT or OSC client can need
        // them. `serve_on` does the same for WebSocket; this covers a pod that
        // serves only the adapters. Both calls do nothing the second time.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        let mut handles: Vec<tokio::task::JoinHandle<Result<()>>> = vec![];
        let mut protocol_names: Vec<&str> = vec![];

        // WebSocket server
        #[cfg(feature = "websocket")]
        if let Some(ref addr) = config.websocket_addr {
            info!("Starting WebSocket server on {}", addr);
            protocol_names.push("WebSocket");
            let router = self.clone_internal();
            let addr = addr.clone();
            handles.push(tokio::spawn(
                async move { router.serve_websocket(&addr).await },
            ));
        }

        // QUIC server
        #[cfg(feature = "quic")]
        if let Some(ref quic_config) = config.quic {
            info!("Starting QUIC server on {}", quic_config.addr);
            protocol_names.push("QUIC");
            let router = self.clone_internal();
            let addr = quic_config.addr;
            let cert = quic_config.cert.clone();
            let key = quic_config.key.clone();
            handles.push(tokio::spawn(async move {
                router.serve_quic(addr, cert, key).await
            }));
        }

        // MQTT server adapter
        #[cfg(feature = "mqtt-server")]
        if let Some(mut mqtt_config) = config.mqtt {
            info!("Starting MQTT server on {}", mqtt_config.bind_addr);
            protocol_names.push("MQTT");
            // An authenticated router must not have an anonymous side door:
            // MQTT clients present a token as the password and are held to
            // its scopes, like any other client.
            if self.config.security_mode == SecurityMode::Authenticated {
                mqtt_config.require_auth = true;
            }
            let mut adapter = crate::adapters::MqttServerAdapter::new(
                mqtt_config,
                Arc::clone(&self.sessions),
                Arc::clone(&self.subscriptions),
                Arc::clone(&self.state),
            );
            if let Some(ref validator) = self.token_validator {
                adapter = adapter.with_validator(Arc::clone(validator));
            }
            if let Some(ref write_validator) = self.write_validator {
                adapter = adapter.with_write_validator(Arc::clone(write_validator));
            }
            let adapter = adapter.with_bus(Arc::clone(&self.bus_interest));
            handles.push(tokio::spawn(async move { adapter.serve().await }));
        }

        // OSC server adapter
        #[cfg(feature = "osc-server")]
        if let Some(osc_config) = config.osc {
            info!("Starting OSC server on {}", osc_config.bind_addr);
            if self.config.security_mode == SecurityMode::Authenticated {
                warn!(
                    "OSC has no authentication: anyone who can reach {} can read and write \
                     through it although the router requires tokens",
                    osc_config.bind_addr
                );
            }
            protocol_names.push("OSC");
            let adapter = crate::adapters::OscServerAdapter::new(
                osc_config,
                Arc::clone(&self.sessions),
                Arc::clone(&self.subscriptions),
                Arc::clone(&self.state),
            )
            .with_bus(Arc::clone(&self.bus_interest));
            handles.push(tokio::spawn(async move { adapter.serve().await }));
        }

        if handles.is_empty() {
            return Err(RouterError::Config("No protocols configured".into()));
        }

        info!(
            "Multi-protocol server running with {} protocols: {}",
            handles.len(),
            protocol_names.join(", ")
        );

        *self.running.write() = true;

        self.ensure_background_tasks();

        // Wait for any server to complete (usually due to error or shutdown)
        loop {
            if handles.is_empty() {
                break;
            }

            let (result, _index, remaining) = select_all(handles).await;
            handles = remaining;

            match result {
                Ok(Ok(())) => {
                    // Server completed normally (shutdown)
                    debug!("Protocol server completed normally");
                }
                Ok(Err(e)) => {
                    error!("Protocol server error: {}", e);
                    // Continue running other servers
                }
                Err(e) => {
                    error!("Protocol server task panicked: {}", e);
                    // Continue running other servers
                }
            }
        }

        Ok(())
    }

    /// Get shared state references for use by adapters
    #[allow(clippy::type_complexity)]
    pub fn shared_state(
        &self,
    ) -> (
        Arc<DashMap<SessionId, Arc<Session>>>,
        Arc<SubscriptionManager>,
        Arc<RouterState>,
    ) {
        (
            Arc::clone(&self.sessions),
            Arc::clone(&self.subscriptions),
            Arc::clone(&self.state),
        )
    }

    /// Internal clone for spawning transport tasks.
    /// Shares all Arc state with the original.
    fn clone_internal(&self) -> Self {
        Self {
            config: self.config.clone(),
            pod_id: self.pod_id.clone(),
            sessions: Arc::clone(&self.sessions),
            subscriptions: Arc::clone(&self.subscriptions),
            state: Arc::clone(&self.state),
            running: Arc::clone(&self.running),
            shutdown: Arc::clone(&self.shutdown),
            token_validator: self.token_validator.clone(),
            p2p_capabilities: Arc::clone(&self.p2p_capabilities),
            gesture_registry: self.gesture_registry.clone(),
            write_validator: self.write_validator.clone(),
            snapshot_filter: self.snapshot_filter.clone(),
            transforms: self.transforms.clone(),
            bus_interest: Arc::clone(&self.bus_interest),
            bus_inbound: self.bus_inbound.clone(),
            presence: Arc::clone(&self.presence),
            presence_heartbeat: self.presence_heartbeat,
            event_log: self.event_log.clone(),
            token_recheck: self.token_recheck,
            background: Arc::clone(&self.background),
            #[cfg(feature = "rules")]
            rules_engine: self.rules_engine.clone(),
        }
    }

    /// Get active gesture count (for diagnostics)
    pub fn active_gesture_count(&self) -> usize {
        self.gesture_registry
            .as_ref()
            .map(|r| r.active_count())
            .unwrap_or(0)
    }

    /// Handle a new connection
    fn handle_connection(
        &self,
        sender: Arc<dyn TransportSender>,
        mut receiver: impl TransportReceiver + 'static,
        addr: SocketAddr,
    ) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let state = Arc::clone(&self.state);
        let config = self.config.clone();
        let running = Arc::clone(&self.running);
        let mut shutdown_rx = self.shutdown.subscribe();
        let token_validator = self.token_validator.clone();
        let security_mode = self.config.security_mode;
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let gesture_registry = self.gesture_registry.clone();
        let write_validator = self.write_validator.clone();
        let snapshot_filter = self.snapshot_filter.clone();
        let transforms = self.transforms.clone();
        let bus_interest = Arc::clone(&self.bus_interest);
        let presence = Arc::clone(&self.presence);
        let event_log = self.event_log.clone();
        #[cfg(feature = "rules")]
        let rules_engine = self.rules_engine.clone();

        let conn_span =
            tracing::info_span!("connection", session_id = tracing::field::Empty, remote = %addr);

        tokio::spawn(
            async move {
                let mut session: Option<Arc<Session>> = None;
                let mut handshake_complete = false;

                // Phase 1: Wait for Hello message with timeout
                let handshake_result = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                    loop {
                        match receiver.recv().await {
                            Some(TransportEvent::Data(data)) => {
                                // Decode and check if it's a Hello message
                                match codec::decode(&data) {
                                    Ok((msg, _)) => {
                                        if matches!(msg, Message::Hello(_)) {
                                            return Some(data);
                                        } else {
                                            // Non-Hello message before handshake
                                            warn!(
                                            "Received non-Hello message before handshake from {}",
                                            addr
                                        );
                                            return None;
                                        }
                                    }
                                    Err(e) => {
                                        warn!("Decode error during handshake from {}: {}", addr, e);
                                        return None;
                                    }
                                }
                            }
                            Some(TransportEvent::Disconnected { .. }) | None => {
                                return None;
                            }
                            Some(TransportEvent::Error(e)) => {
                                error!("Transport error during handshake from {}: {}", addr, e);
                                return None;
                            }
                            _ => {}
                        }
                    }
                })
                .await;

                // Check handshake result
                let hello_data = match handshake_result {
                    Ok(Some(data)) => data,
                    Ok(None) => {
                        info!("Handshake failed for {}", addr);
                        return;
                    }
                    Err(_) => {
                        warn!(
                            "Handshake timeout for {} after {:?}",
                            addr, HANDSHAKE_TIMEOUT
                        );
                        return;
                    }
                };

                // Process the Hello message
                if let Ok((msg, frame)) = codec::decode(&hello_data) {
                    let ctx = handlers::HandlerContext {
                        session: &session,
                        sender: &sender,
                        sessions: &sessions,
                        subscriptions: &subscriptions,
                        state: &state,
                        config: &config,
                        security_mode,
                        token_validator: &token_validator,
                        p2p_capabilities: &p2p_capabilities,
                        gesture_registry: &gesture_registry,
                        write_validator: &write_validator,
                        snapshot_filter: &snapshot_filter,
                        transforms: &transforms,
                        bus_interest: &bus_interest,
                        presence: &presence,
                        event_log: &event_log,
                        #[cfg(feature = "rules")]
                        rules_engine: &rules_engine,
                    };
                    if let Some(response) = handlers::handle_message(&msg, &frame, &ctx).await {
                        match response {
                            handlers::MessageResult::NewSession(s) => {
                                tracing::Span::current()
                                    .record("session_id", tracing::field::display(&s.id));
                                session = Some(s);
                                handshake_complete = true;
                            }
                            handlers::MessageResult::Send(bytes) => {
                                let _ = sender.send(bytes).await;
                            }
                            handlers::MessageResult::Disconnect => {
                                info!(
                                    "Disconnecting client {} due to auth failure during handshake",
                                    addr
                                );
                                return;
                            }
                            _ => {}
                        }
                    }
                }

                if !handshake_complete {
                    debug!("Handshake incomplete for {}", addr);
                    return;
                }

                // The session this connection owns for the rest of its life.
                // Nothing replaces it after the handshake.
                let Some(conn_session) = session.clone() else {
                    return;
                };

                // A token with an expiry ends the session at that moment.
                let token_expiry = crate::session::sleep_until_token_expiry(conn_session.token_expires_at());
                tokio::pin!(token_expiry);

                // Phase 2: Main message loop (after successful handshake)
                let mut close_transport = false;
                while *running.read() {
                    let event = tokio::select! {
                        _ = shutdown_rx.changed() => {
                            info!("Closing connection {} due to router shutdown", addr);
                            close_transport = true;
                            break;
                        }
                        _ = &mut token_expiry => {
                            info!("Closing connection {}: token expired", addr);
                            send_close_error(&conn_session, 302, "Token has expired".to_string());
                            close_transport = true;
                            break;
                        }
                        _ = conn_session.evicted() => {
                            // The idle sweep already tore the session down.
                            // Stop here rather than keep serving a session the
                            // router no longer routes to.
                            info!("Closing connection {}: session evicted", addr);
                            close_transport = true;
                            break;
                        }
                        event = receiver.recv() => event,
                    };
                    match event {
                        Some(TransportEvent::Data(data)) => {
                            // Any message from the client is activity. Without
                            // this only outbound sends counted, so a client
                            // that publishes but is sent nothing looked idle.
                            conn_session.touch();

                            // Check rate limit before processing
                            if config.rate_limiting_enabled {
                                if let Some(ref s) = session {
                                    if !s.check_rate_limit(config.max_messages_per_second) {
                                        warn!(
                                            "Rate limit exceeded for session {} ({} msgs/sec > {})",
                                            s.id,
                                            s.messages_per_second(),
                                            config.max_messages_per_second
                                        );
                                        // Send error and continue (don't disconnect for rate limiting)
                                        let error = Message::Error(ErrorMessage {
                                            code: 429, // Too Many Requests
                                            message: format!(
                                                "Rate limit exceeded: {} messages/second",
                                                config.max_messages_per_second
                                            ),
                                            address: None,
                                            correlation_id: None,
                                        });
                                        if let Ok(bytes) = codec::encode(&error) {
                                            let _ = sender.send(bytes).await;
                                        }
                                        continue;
                                    }
                                }
                            }

                            // Decode message
                            match codec::decode(&data) {
                                Ok((msg, frame)) => {
                                    let ctx = handlers::HandlerContext {
                                        session: &session,
                                        sender: &sender,
                                        sessions: &sessions,
                                        subscriptions: &subscriptions,
                                        state: &state,
                                        config: &config,
                                        security_mode,
                                        token_validator: &token_validator,
                                        p2p_capabilities: &p2p_capabilities,
                                        gesture_registry: &gesture_registry,
                                        write_validator: &write_validator,
                                        snapshot_filter: &snapshot_filter,
                                        transforms: &transforms,
                                        bus_interest: &bus_interest,
                                        presence: &presence,
                                        event_log: &event_log,
                                        #[cfg(feature = "rules")]
                                        rules_engine: &rules_engine,
                                    };
                                    if let Some(response) =
                                        handlers::handle_message(&msg, &frame, &ctx).await
                                    {
                                        match response {
                                            handlers::MessageResult::NewSession(s) => {
                                                // Only the handshake creates a
                                                // session; the HELLO handler
                                                // rejects a repeat. If one is
                                                // ever produced here, discard
                                                // it instead of replacing the
                                                // live session, which would
                                                // orphan that session's state.
                                                warn!(
                                                    "Discarding unexpected new session {} on established connection {}",
                                                    s.id, addr
                                                );
                                                sessions.remove(&s.id);
                                            }
                                            handlers::MessageResult::Send(bytes) => {
                                                if let Err(e) = sender.send(bytes).await {
                                                    error!("Send error: {}", e);
                                                    break;
                                                }
                                            }
                                            handlers::MessageResult::Broadcast(bytes, exclude) => {
                                                handlers::broadcast_to_subscribers(
                                                    &bytes,
                                                    &sessions,
                                                    &exclude,
                                                    SignalType::Event,
                                                    None,
                                                );
                                            }
                                            handlers::MessageResult::Disconnect => {
                                                info!(
                                                    "Disconnecting client {} due to auth failure",
                                                    addr
                                                );
                                                break;
                                            }
                                            handlers::MessageResult::None => {}
                                        }
                                    }
                                }
                                Err(e) => {
                                    warn!("Decode error from {}: {}", addr, e);
                                }
                            }
                        }
                        Some(TransportEvent::Disconnected { reason }) => {
                            info!("Client {} disconnected: {:?}", addr, reason);
                            break;
                        }
                        Some(TransportEvent::Error(e)) => {
                            error!("Transport error from {}: {}", addr, e);
                            break;
                        }
                        None => {
                            break;
                        }
                        _ => {}
                    }
                }

                // On a router-initiated close (shutdown or eviction), close the
                // transport cleanly so the client observes a close rather than
                // a dropped socket. The write-drain loop flushes any queued
                // frames as the sender drops.
                if close_transport {
                    let _ = sender.close().await;
                }

                // Cleanup session. A no-op if the idle sweep got here first.
                info!("Removing session {}", conn_session.id);
                teardown_session(
                    &conn_session.id,
                    &sessions,
                    &subscriptions,
                    &bus_interest,
                    &p2p_capabilities,
                    &presence,
                )
                .await;
                #[cfg(feature = "metrics")]
                metrics::gauge!("clasp_sessions_active").decrement(1.0);
            }
            .instrument(conn_span),
        );
    }

    /// Stop the router.
    ///
    /// Flips the running flag and broadcasts a shutdown signal so the accept
    /// loop stops accepting and every connection read loop breaks promptly.
    /// In-flight queued sends drain as each connection's sender is dropped.
    pub fn stop(&self) {
        *self.running.write() = false;
        // The background tasks exit on the shutdown signal below. Clear the
        // start-once guard first so a later serve starts a new set.
        self.background
            .started
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // Wake the accept loop and all connection read loops. Ignore the error
        // returned when there are no live receivers (nothing was serving).
        let _ = self.shutdown.send(true);
    }

    /// Get session count
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Get state
    pub fn state(&self) -> &RouterState {
        &self.state
    }

    /// Get subscription count
    pub fn subscription_count(&self) -> usize {
        self.subscriptions.len()
    }
}

impl Default for Router {
    fn default() -> Self {
        Self::new(RouterConfig::default())
    }
}

/// Release everything the router holds for a session: its entry in the
/// session map, its subscriptions, the cross-pod bus interest those
/// registered, its P2P capability, and its presence entry. Returns the
/// session if it was still in the map.
///
/// This is the single teardown used by the connection close path, the idle
/// sweep and the presence heartbeat, so they cannot drift apart. It is
/// idempotent: a connection whose session was already evicted runs it again
/// on exit and finds nothing left to release.
async fn teardown_session(
    session_id: &SessionId,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> Option<Arc<Session>> {
    let session = sessions.remove(session_id).map(|(_, session)| session);
    subscriptions.remove_session(session_id);
    bus_interest.remove_session(session_id).await;
    p2p_capabilities.unregister(session_id);
    if let Some(ref session) = session {
        release_presence(session, presence).await;
    }
    session
}

/// Why a session's token no longer holds, as the error code and message to
/// close it with, or `None` if it still grants exactly the session's scopes.
fn token_recheck_verdict(session: &Session, result: &ValidationResult) -> Option<(u16, String)> {
    match result {
        ValidationResult::Valid(info) => {
            if info.is_expired() {
                return Some((302, "Token has expired".to_string()));
            }
            let mut granted: Vec<&str> = info.scopes.iter().map(|s| s.as_str()).collect();
            let mut held: Vec<&str> = session.scopes().iter().map(|s| s.as_str()).collect();
            granted.sort_unstable();
            held.sort_unstable();
            if granted != held {
                return Some((
                    301,
                    "Token scopes changed; reconnect to use the new scopes".to_string(),
                ));
            }
            None
        }
        ValidationResult::Expired => Some((302, "Token has expired".to_string())),
        ValidationResult::Invalid(reason) => {
            Some((300, format!("Token is no longer valid: {}", reason)))
        }
        ValidationResult::NotMyToken => Some((300, "Token is no longer recognized".to_string())),
    }
}

/// Consecutive passes a token must be reported invalid or unknown before its
/// session is closed. A validator backed by a store reports a store error as
/// `Invalid`, so one failed lookup must not close every session it serves.
const TOKEN_INVALID_STRIKES: u32 = 2;

/// Validate every authenticated session's token again and close the ones
/// that no longer hold (see [`token_recheck_verdict`]).
///
/// An expired token or changed scopes close the session on the first pass.
/// An invalid or unknown token (error 300) does so only on the
/// [`TOKEN_INVALID_STRIKES`]th consecutive pass; `strikes` carries the count
/// between passes and forgets sessions that pass or are gone.
///
/// Validators are synchronous and some verify signatures, so the pass runs
/// on the blocking pool, and each distinct token is validated once however
/// many sessions share it. Sessions are torn down here, the same way the idle
/// sweep does it, so nothing is routed to them once the pass returns.
async fn revalidate_session_tokens(
    validator: &Arc<dyn TokenValidator>,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
    strikes: &mut std::collections::HashMap<SessionId, u32>,
) {
    let held: Vec<Arc<Session>> = sessions
        .iter()
        .filter(|entry| entry.value().token.is_some())
        .map(|entry| Arc::clone(entry.value()))
        .collect();
    if held.is_empty() {
        strikes.clear();
        return;
    }

    let validator = Arc::clone(validator);
    let verdicts = tokio::task::spawn_blocking(move || {
        let mut results: std::collections::HashMap<String, ValidationResult> =
            std::collections::HashMap::new();
        let mut verdicts = Vec::new();
        for session in held {
            let Some(token) = session.token.as_deref() else {
                continue;
            };
            let result = results
                .entry(token.to_string())
                .or_insert_with(|| validator.validate(token));
            if let Some(verdict) = token_recheck_verdict(&session, result) {
                verdicts.push((session, verdict));
            }
        }
        verdicts
    })
    .await;
    let verdicts = match verdicts {
        Ok(verdicts) => verdicts,
        Err(e) => {
            error!("Token recheck pass failed: {}", e);
            return;
        }
    };

    // Only sessions reported invalid again keep their count.
    let mut previous = std::mem::take(strikes);
    let mut closing = Vec::new();
    for (session, (code, message)) in verdicts {
        if code == 300 {
            let count = previous.remove(&session.id).unwrap_or(0) + 1;
            if count < TOKEN_INVALID_STRIKES {
                debug!(
                    "Session {}: token reported invalid ({}); closing if it is again",
                    session.id, message
                );
                strikes.insert(session.id.clone(), count);
                continue;
            }
        }
        closing.push((session, (code, message)));
    }

    for (session, (code, message)) in closing {
        warn!(
            "Closing session {}: token recheck failed ({}): {}",
            session.id, code, message
        );
        #[cfg(feature = "metrics")]
        metrics::counter!("clasp_token_recheck_closed_total", "code" => code.to_string())
            .increment(1);
        // Already gone (closed by the client meanwhile): nothing to do.
        if teardown_session(
            &session.id,
            sessions,
            subscriptions,
            bus_interest,
            p2p_capabilities,
            presence,
        )
        .await
        .is_some()
        {
            close_evicted(&session, code, message).await;
        }
    }
}

/// Send a session one error frame without waiting on a full queue.
fn send_close_error(session: &Session, code: u16, message: String) {
    let error = Message::Error(ErrorMessage {
        code,
        message,
        address: None,
        correlation_id: None,
    });
    if let Ok(bytes) = codec::encode(&error) {
        let _ = session.try_send(bytes);
    }
}

/// Remove a session's presence entry, once. The removal is fenced on this
/// pod's id, so an entry another pod has taken over is left in place. A
/// session that was never recorded (an adapter session, or any session when
/// no store is configured) costs one flag test.
async fn release_presence(session: &Session, presence: &SessionPresence) {
    if session.take_presence_tracked() {
        presence.unregister(&session.id).await;
    }
}

/// Finish evicting a session whose teardown has already run: tell the client
/// why without waiting on a peer that may be gone, stop its connection task,
/// and close the transport. `evict` stops the task directly; the transport
/// close alone would depend on the peer answering it.
async fn close_evicted(session: &Session, code: u16, message: String) {
    send_close_error(session, code, message);
    session.evict();
    let _ = session.close().await;
}

/// One presence heartbeat: refresh every recorded session in a single store
/// call and act on the answer.
///
/// `failing` carries the failure streak across passes so an unreachable store
/// produces one warning, not one per tick.
async fn presence_heartbeat_pass(
    presence: &SessionPresence,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    failing: &mut bool,
) {
    // The mailbox is subscribed at serve time. If that failed, keep trying
    // here so the pod becomes reachable once the bus recovers. With the
    // mailbox in place this is one uncontended lock.
    presence.ensure_mailbox(bus_interest).await;

    let session_ids: Vec<SessionId> = sessions
        .iter()
        .filter(|entry| entry.value().is_presence_tracked())
        .map(|entry| entry.key().clone())
        .collect();
    if session_ids.is_empty() {
        return;
    }

    let lost = match presence.heartbeat(&session_ids).await {
        Ok(lost) => {
            if *failing {
                info!("Presence heartbeat recovered");
                *failing = false;
            }
            lost
        }
        Err(e) => {
            if *failing {
                debug!("Presence heartbeat still failing: {}", e);
            } else {
                warn!(
                    "Presence heartbeat for {} sessions failed, retrying every tick: {}",
                    session_ids.len(),
                    e
                );
                *failing = true;
            }
            // No ownership answer, so evict nothing. The store may still have
            // applied part or all of the call (a reply that missed its
            // deadline, or a later chunk that failed), so the cleanup below
            // runs anyway.
            Vec::new()
        }
    };

    for session_id in &lost {
        evict_lost_session(
            session_id,
            sessions,
            subscriptions,
            bus_interest,
            p2p_capabilities,
            presence,
        )
        .await;
    }

    // A session that ended after the snapshot was taken unregistered itself,
    // and then this heartbeat put its entry back (an absent entry is
    // re-created). Left alone that entry would point senders at this pod
    // until the TTL ran out. The teardown removes the session from the map
    // before it unregisters, so any snapshot id no longer in the map is such
    // a candidate. The removal is fenced, so it cannot hurt another owner.
    for session_id in &session_ids {
        if !sessions.contains_key(session_id) && !lost.contains(session_id) {
            presence.unregister(session_id).await;
        }
    }
}

/// Evict a session the presence store says another pod now owns. Returns
/// whether a local session was evicted.
///
/// The teardown is the one the idle sweep uses. The presence entry belongs to
/// the other pod now, so it is not unregistered.
async fn evict_lost_session(
    session_id: &SessionId,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> bool {
    let Some((_, session)) = sessions.remove(session_id) else {
        // Already gone: it disconnected while the heartbeat was in flight.
        return false;
    };
    warn!(
        "Session {} is registered to another pod; evicting it from pod {}",
        session_id,
        presence.pod_id()
    );
    // Not ours to remove any more.
    session.take_presence_tracked();
    teardown_session(
        session_id,
        sessions,
        subscriptions,
        bus_interest,
        p2p_capabilities,
        presence,
    )
    .await;
    close_evicted(
        &session,
        501,
        "Session is now registered on another node. Reconnect to resume.".to_string(),
    )
    .await;
    true
}

/// One pass of the idle sweep over every session that has been idle for
/// longer than `timeout`. Returns how many sessions were evicted.
///
/// Idle is not the same as gone. A client that is quiet in both directions
/// for longer than the timeout, such as a sensor that publishes every ten
/// minutes, is still a working client. So the sweep asks before it evicts:
/// the first pass that finds a session idle sends it a PING, and only a
/// session that is still silent on a later pass is evicted. A client that
/// answers (PONG, or anything else) keeps its session and its subscriptions.
/// A session is therefore evicted one sweep interval after it passes the
/// timeout, not at the timeout itself.
///
/// An evicted session is torn down exactly as a disconnect would, and then
/// its connection is closed. Closing matters. Without it the connection task
/// keeps running with a session the router no longer routes to: the client
/// stays connected but silently receives nothing, with no cue to reconnect.
async fn evict_idle_sessions(
    timeout: Duration,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> usize {
    let mut evicted = 0;
    for session_id in idle_sessions(timeout, sessions) {
        if evict_if_still_idle(
            &session_id,
            timeout,
            sessions,
            subscriptions,
            bus_interest,
            p2p_capabilities,
            presence,
        )
        .await
        {
            evicted += 1;
        }
    }
    evicted
}

/// The sessions that have been idle for longer than `timeout` right now.
fn idle_sessions(timeout: Duration, sessions: &DashMap<SessionId, Arc<Session>>) -> Vec<SessionId> {
    sessions
        .iter()
        .filter(|entry| entry.value().idle_duration() > timeout)
        .map(|entry| entry.key().clone())
        .collect()
}

/// Handle one session the scan listed as idle. Evicts it and returns `true`
/// if it is still idle and left an earlier probe unanswered. Otherwise the
/// session stays, and if it is idle it is sent a probe for the next pass to
/// judge.
async fn evict_if_still_idle(
    session_id: &SessionId,
    timeout: Duration,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> bool {
    // Re-check under the map lock: the session may have become active since
    // the scan, in which case it stays.
    let removed = sessions.remove_if(session_id, |_, session| {
        session.idle_duration() > timeout && session.idle_probe_unanswered()
    });
    let Some((_, session)) = removed else {
        let idle = sessions
            .get(session_id)
            .map(|entry| Arc::clone(entry.value()))
            .filter(|session| session.idle_duration() > timeout);
        if let Some(session) = idle {
            debug!("Session {} is idle, probing before eviction", session_id);
            session.send_idle_probe();
        }
        return false;
    };
    info!(
        "Session {} timed out after {:?} idle",
        session_id,
        session.idle_duration()
    );
    teardown_session(
        session_id,
        sessions,
        subscriptions,
        bus_interest,
        p2p_capabilities,
        presence,
    )
    .await;
    // The session left the map above, so the shared teardown did not see it.
    release_presence(&session, presence).await;

    // An idle session is often one whose peer is no longer there, so the
    // close does not wait for the peer.
    close_evicted(
        &session,
        502,
        format!(
            "Session timed out after {} seconds idle. Reconnect to resume.",
            timeout.as_secs()
        ),
    )
    .await;
    true
}

/// Execute pending actions produced by the rules engine, on this pod only.
///
/// Applies SET actions to state and broadcasts to subscribers.
/// PUBLISH actions are encoded and broadcast to matching subscribers.
/// Actions carry an origin like "rule:my_rule_id" to prevent re-triggering.
///
/// Nothing is sent to other pods. The router runs the rules a SET or PUBLISH
/// triggers through a path that also puts their results on its signal bus,
/// since only the pod that took the write runs them. This function is for
/// callers that run rules on their own, such as an interval timer, which in
/// a cluster runs on every pod: sending those results across too would
/// repeat each action once per pod.
#[cfg(feature = "rules")]
pub fn execute_rule_actions(
    actions: Vec<clasp_rules::PendingAction>,
    state: &Arc<RouterState>,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: &Arc<SubscriptionManager>,
) {
    let _ = apply_rule_actions(actions, state, sessions, subscriptions);
}

/// Execute the actions of rules a write on this pod triggered, and send the
/// resulting SETs and PUBLISHes to other pods, as the write itself was.
#[cfg(feature = "rules")]
pub(crate) async fn execute_rule_actions_across_pods(
    actions: Vec<clasp_rules::PendingAction>,
    state: &Arc<RouterState>,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: &Arc<SubscriptionManager>,
    bus: &crate::bus_interest::BusInterest,
) {
    let frames = apply_rule_actions(actions, state, sessions, subscriptions);
    if bus.is_active() {
        for (address, frame) in frames {
            bus.publish(&address, frame).await;
        }
    }
}

/// Apply rule actions locally. Returns each frame delivered, with its
/// address, so a caller can send it to other pods.
#[cfg(feature = "rules")]
fn apply_rule_actions(
    actions: Vec<clasp_rules::PendingAction>,
    state: &Arc<RouterState>,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: &Arc<SubscriptionManager>,
) -> Vec<(String, bytes::Bytes)> {
    let mut frames = Vec::new();
    for action in actions {
        match action.action {
            clasp_rules::RuleAction::Set { address, value } => {
                match state.set(
                    &address,
                    value.clone(),
                    &action.origin,
                    None,
                    false,
                    false,
                    None,
                ) {
                    Ok(revision) => {
                        let subscribers =
                            subscriptions.find_subscribers(&address, Some(SignalType::Param));
                        let set_msg = Message::Set(SetMessage {
                            address: address.clone(),
                            value,
                            revision: Some(revision),
                            lock: false,
                            unlock: false,
                            ttl: None,
                        });
                        if let Ok(bytes) = codec::encode(&set_msg) {
                            let key: std::sync::Arc<str> = std::sync::Arc::from(address.as_str());
                            for sub_session_id in subscribers {
                                if let Some(sub_session) = sessions.get(&sub_session_id) {
                                    crate::handlers::try_send_with_drop_tracking_sync(
                                        sub_session.value(),
                                        bytes.clone(),
                                        &sub_session_id,
                                        SignalType::Param,
                                        Some(key.clone()),
                                    );
                                }
                            }
                            frames.push((address.clone(), bytes));
                        }
                        debug!("Rule {} applied SET to {}", action.rule_id, address);
                    }
                    Err(e) => {
                        warn!("Rule {} SET to {} failed: {:?}", action.rule_id, address, e);
                    }
                }
            }
            clasp_rules::RuleAction::Publish {
                address,
                signal,
                value,
            } => {
                let pub_msg = Message::Publish(PublishMessage {
                    address: address.clone(),
                    signal: Some(signal),
                    value,
                    payload: None,
                    samples: None,
                    rate: None,
                    id: None,
                    phase: None,
                    timestamp: None,
                    timeline: None,
                });
                let subscribers = subscriptions.find_subscribers(&address, Some(signal));
                if let Ok(bytes) = codec::encode(&pub_msg) {
                    for sub_session_id in subscribers {
                        if let Some(sub_session) = sessions.get(&sub_session_id) {
                            crate::handlers::try_send_with_drop_tracking_sync(
                                sub_session.value(),
                                bytes.clone(),
                                &sub_session_id,
                                signal,
                                None,
                            );
                        }
                    }
                    frames.push((address.clone(), bytes));
                }
                debug!("Rule {} applied PUBLISH to {}", action.rule_id, address);
            }
            clasp_rules::RuleAction::SetFromTrigger { address, transform } => {
                if let Some(current) = state.get(&address) {
                    let transformed = transform.apply(&current);
                    match state.set(
                        &address,
                        transformed.clone(),
                        &action.origin,
                        None,
                        false,
                        false,
                        None,
                    ) {
                        Ok(revision) => {
                            let subscribers =
                                subscriptions.find_subscribers(&address, Some(SignalType::Param));
                            let set_msg = Message::Set(SetMessage {
                                address: address.clone(),
                                value: transformed,
                                revision: Some(revision),
                                lock: false,
                                unlock: false,
                                ttl: None,
                            });
                            if let Ok(bytes) = codec::encode(&set_msg) {
                                let key: std::sync::Arc<str> =
                                    std::sync::Arc::from(address.as_str());
                                for sub_session_id in subscribers {
                                    if let Some(sub_session) = sessions.get(&sub_session_id) {
                                        crate::handlers::try_send_with_drop_tracking_sync(
                                            sub_session.value(),
                                            bytes.clone(),
                                            &sub_session_id,
                                            SignalType::Param,
                                            Some(key.clone()),
                                        );
                                    }
                                }
                                frames.push((address.clone(), bytes));
                            }
                            debug!(
                                "Rule {} applied SetFromTrigger to {}",
                                action.rule_id, address
                            );
                        }
                        Err(e) => {
                            warn!(
                                "Rule {} SetFromTrigger to {} failed: {:?}",
                                action.rule_id, address, e
                            );
                        }
                    }
                }
            }
            clasp_rules::RuleAction::Delay { .. } => {
                // Delay actions are handled at a higher level (relay timer tasks)
            }
        }
    }
    frames
}

/// Whether a federation `request` pattern is covered by a `declared`
/// namespace: every address the request can match is one the namespace
/// matches, by [`Pattern::covers`](clasp_core::address::Pattern::covers).
/// `/sensors/temp/**` is covered by `/sensors/**`; `/a/x/c` is not covered by
/// `/a/**/b`, which an earlier version of this check let through.
#[cfg(feature = "federation")]
pub(crate) fn federation_pattern_covered_by(request: &str, declared: &str) -> bool {
    request == declared
        || clasp_core::address::Pattern::compile(declared).is_ok_and(|ns| ns.covers(request))
}

#[cfg(all(test, feature = "federation"))]
mod federation_tests;

#[cfg(test)]
mod transform_tests;

#[cfg(test)]
mod pod_id_tests;

#[cfg(all(test, feature = "websocket"))]
mod bus_inbound_tests;

#[cfg(all(test, feature = "websocket"))]
mod background_task_tests;

#[cfg(test)]
mod session_lifecycle_tests;

#[cfg(all(test, feature = "journal"))]
mod replay_tests;

#[cfg(test)]
mod presence_heartbeat_tests;
