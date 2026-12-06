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
mod federation_tests {
    use super::*;

    // --- federation_pattern_covered_by tests ---

    #[test]
    fn test_exact_match() {
        assert!(federation_pattern_covered_by(
            "/sensors/temp",
            "/sensors/temp"
        ));
    }

    #[test]
    fn test_concrete_within_globstar() {
        assert!(federation_pattern_covered_by(
            "/sensors/temp/1",
            "/sensors/**"
        ));
        assert!(federation_pattern_covered_by(
            "/sensors/temp",
            "/sensors/**"
        ));
    }

    #[test]
    fn test_sub_pattern_within_globstar() {
        assert!(federation_pattern_covered_by(
            "/sensors/temp/**",
            "/sensors/**"
        ));
        assert!(federation_pattern_covered_by(
            "/sensors/temp/*",
            "/sensors/**"
        ));
    }

    #[test]
    fn test_globstar_root_covers_all() {
        assert!(federation_pattern_covered_by("/sensors/**", "/**"));
        assert!(federation_pattern_covered_by("/anything/deep/path", "/**"));
    }

    #[test]
    fn test_disjoint_namespaces_rejected() {
        assert!(!federation_pattern_covered_by("/audio/**", "/sensors/**"));
        assert!(!federation_pattern_covered_by(
            "/audio/mixer",
            "/sensors/**"
        ));
    }

    #[test]
    fn test_wider_pattern_rejected() {
        // Request for /** but declared only /sensors/**
        assert!(!federation_pattern_covered_by("/**", "/sensors/**"));
    }

    #[test]
    fn test_wildcard_in_request_wider_than_literal() {
        // /sensors/* is wider than /sensors/temp (declared)
        assert!(!federation_pattern_covered_by(
            "/sensors/*",
            "/sensors/temp"
        ));
    }

    #[test]
    fn test_declared_single_wildcard() {
        // Declared /sensors/*, request /sensors/temp — covered
        assert!(federation_pattern_covered_by("/sensors/temp", "/sensors/*"));
    }

    // --- Session federation feature tests ---

    #[test]
    fn test_federation_peer_detection() {
        let fed_session = Session::stub_federation("hub-peer");
        assert!(fed_session.is_federation_peer());

        let normal_session = Session::stub(None);
        assert!(!normal_session.is_federation_peer());
    }

    #[test]
    fn test_federation_namespaces_lifecycle() {
        let session = Session::stub_federation("peer");
        assert!(session.federation_namespaces().is_empty());

        session
            .set_federation_namespaces(vec!["/sensors/**".to_string(), "/lights/**".to_string()]);
        let ns = session.federation_namespaces();
        assert_eq!(ns.len(), 2);
        assert!(ns.contains(&"/sensors/**".to_string()));
        assert!(ns.contains(&"/lights/**".to_string()));

        // Re-declare replaces
        session.set_federation_namespaces(vec!["/audio/**".to_string()]);
        let ns = session.federation_namespaces();
        assert_eq!(ns.len(), 1);
        assert_eq!(ns[0], "/audio/**");
    }

    #[test]
    fn test_federation_router_id() {
        let session = Session::stub_federation("peer");
        assert!(session.federation_router_id().is_none());

        session.set_federation_router_id("hub-alpha".to_string());
        assert_eq!(session.federation_router_id().unwrap(), "hub-alpha");
    }

    #[test]
    fn test_federation_subscription_id_range() {
        // Federation subscriptions use IDs starting at 50000
        // User subscriptions typically use small sequential IDs
        // Verify the ranges don't overlap with typical usage
        let session = Session::stub_federation("peer");
        session.add_subscription(1); // user sub
        session.add_subscription(50000); // federation sub
        session.add_subscription(50001); // federation sub

        let subs = session.subscriptions();
        assert_eq!(subs.len(), 3);
        assert!(subs.contains(&1));
        assert!(subs.contains(&50000));
        assert!(subs.contains(&50001));

        // Remove federation sub, user sub remains
        session.remove_subscription(50000);
        let subs = session.subscriptions();
        assert_eq!(subs.len(), 2);
        assert!(subs.contains(&1));
        assert!(!subs.contains(&50000));
    }

    // --- Resource limit constant tests ---

    #[test]
    fn test_resource_limits_are_sane() {
        // Verify the constants are within reasonable bounds
        // (these are compile-time checks essentially)
        const MAX_PATTERNS: usize = 1000;
        const MAX_REVISIONS: usize = 10_000;
        const _: () = assert!(MAX_PATTERNS > 0 && MAX_PATTERNS <= 10_000);
        const _: () = assert!(MAX_REVISIONS > 0 && MAX_REVISIONS <= 100_000);
    }

    // --- Pattern matcher edge case / fuzz tests ---

    #[test]
    fn test_empty_strings() {
        // Empty patterns should not match anything useful
        assert!(federation_pattern_covered_by("", ""));
        assert!(!federation_pattern_covered_by("/a", ""));
        assert!(!federation_pattern_covered_by("", "/a"));
    }

    #[test]
    fn test_root_slash_only() {
        // Root path edge cases
        assert!(federation_pattern_covered_by("/", "/"));
        assert!(federation_pattern_covered_by("/", "/**"));
    }

    #[test]
    fn test_trailing_slash() {
        // Trailing slash creates an empty segment that gets filtered
        assert!(federation_pattern_covered_by("/sensors/", "/sensors/**"));
        assert!(federation_pattern_covered_by(
            "/sensors/temp/",
            "/sensors/**"
        ));
    }

    #[test]
    fn test_double_slashes() {
        // An empty segment is a segment: `//sensors//temp` is not under
        // `/sensors`, and the snapshot of it would not be either.
        assert!(!federation_pattern_covered_by(
            "//sensors//temp",
            "/sensors/**"
        ));
        assert!(federation_pattern_covered_by("//sensors//temp", "/**"));
    }

    #[test]
    fn test_globstar_in_the_middle_of_declared() {
        assert!(federation_pattern_covered_by("/a/x/b", "/a/**/b"));
        assert!(federation_pattern_covered_by("/a/*/b", "/a/**/b"));
        assert!(!federation_pattern_covered_by("/a/x/c", "/a/**/b"));
        assert!(!federation_pattern_covered_by("/a/*/c", "/a/**/b"));
        assert!(!federation_pattern_covered_by("/a/**", "/a/**/b"));
    }

    #[test]
    fn test_deep_nesting_under_globstar() {
        assert!(federation_pattern_covered_by("/a/b/c/d/e/f/g", "/**"));
        assert!(federation_pattern_covered_by("/a/b/c/d/e/f/g/**", "/**"));
        assert!(federation_pattern_covered_by("/a/b/c/d/e", "/a/**"));
        assert!(!federation_pattern_covered_by("/a/b/c/d/e", "/b/**"));
    }

    #[test]
    fn test_single_wildcard_depth_mismatch() {
        // /a/* covers one level under /a/; request for deeper path is NOT covered
        assert!(federation_pattern_covered_by("/a/b", "/a/*"));
        assert!(!federation_pattern_covered_by("/a/b/c", "/a/*"));
    }

    #[test]
    fn test_wildcard_request_vs_literal_declared() {
        // Request with wildcard is wider than literal — should be rejected
        assert!(!federation_pattern_covered_by("/a/*", "/a/b"));
        assert!(!federation_pattern_covered_by("/a/**", "/a/b"));
        assert!(!federation_pattern_covered_by("/a/**", "/a/b/c"));
    }

    #[test]
    fn test_request_globstar_vs_declared_single_wildcard() {
        // /a/** is wider than /a/* — should be rejected
        assert!(!federation_pattern_covered_by("/a/**", "/a/*"));
    }

    #[test]
    fn test_mixed_wildcards_in_declared() {
        // Declared /a/*/c/** should cover /a/x/c/d
        assert!(federation_pattern_covered_by("/a/x/c/d", "/a/*/c/**"));
        // But not /a/x/y/d (wrong segment at position 2)
        assert!(!federation_pattern_covered_by("/a/x/y/d", "/a/*/c/**"));
    }

    #[test]
    fn test_request_pattern_with_wildcards_in_middle() {
        // Request /a/*/c is wider at position 1 than declared /a/b/**
        // even though declared covers deeper paths under /a/b
        assert!(!federation_pattern_covered_by("/a/*/c", "/a/b/**"));
    }

    #[test]
    fn test_identical_wildcard_patterns() {
        assert!(federation_pattern_covered_by("/**", "/**"));
        assert!(federation_pattern_covered_by("/a/**", "/a/**"));
        assert!(federation_pattern_covered_by("/a/*", "/a/*"));
    }

    #[test]
    fn test_path_traversal_segments() {
        // ".." is just a literal segment in CLASP, not filesystem traversal
        assert!(!federation_pattern_covered_by(
            "/../sensors/temp",
            "/sensors/**"
        ));
        assert!(federation_pattern_covered_by("/../sensors/temp", "/**"));
    }

    #[test]
    fn test_single_segment_patterns() {
        assert!(federation_pattern_covered_by("/a", "/a"));
        assert!(!federation_pattern_covered_by("/a", "/b"));
        assert!(federation_pattern_covered_by("/a", "/*"));
        assert!(federation_pattern_covered_by("/a", "/**"));
    }

    #[test]
    fn test_declared_shorter_than_request_no_wildcard() {
        // Declared /a/b does not cover /a/b/c — no wildcard means exact depth only
        assert!(!federation_pattern_covered_by("/a/b/c", "/a/b"));
    }

    #[test]
    fn test_request_shorter_than_declared() {
        // Request /a doesn't match declared /a/b (request must be within declared scope)
        assert!(!federation_pattern_covered_by("/a", "/a/b"));
    }
}

#[cfg(test)]
mod transform_tests {
    use super::*;
    use clasp_core::Value;

    /// A test transform that doubles numeric values for /sensors/** addresses.
    struct DoubleTransform;

    impl SignalTransform for DoubleTransform {
        fn transform(&self, address: &str, value: &Value) -> Option<Value> {
            if clasp_core::address::glob_match("/sensors/**", address) {
                match value {
                    Value::Float(f) => Some(Value::Float(f * 2.0)),
                    Value::Int(i) => Some(Value::Int(i * 2)),
                    _ => None,
                }
            } else {
                None
            }
        }
    }

    /// A transform that always returns None (passthrough / no-op).
    struct PassthroughTransform;

    impl SignalTransform for PassthroughTransform {
        fn transform(&self, _address: &str, _value: &Value) -> Option<Value> {
            None
        }
    }

    /// A transform that clamps floats into [0.0, 1.0].
    struct ClampTransform;

    impl SignalTransform for ClampTransform {
        fn transform(&self, _address: &str, value: &Value) -> Option<Value> {
            match value {
                Value::Float(f) => {
                    let clamped = f.clamp(0.0, 1.0);
                    if (clamped - f).abs() > f64::EPSILON {
                        Some(Value::Float(clamped))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }

    // -- Transform trait logic tests --

    #[test]
    fn transform_applied_to_matching_address() {
        let t = DoubleTransform;
        let result = t.transform("/sensors/temp", &Value::Float(22.5));
        assert_eq!(result, Some(Value::Float(45.0)));
    }

    #[test]
    fn transform_applied_to_int_value() {
        let t = DoubleTransform;
        let result = t.transform("/sensors/pressure", &Value::Int(50));
        assert_eq!(result, Some(Value::Int(100)));
    }

    #[test]
    fn transform_skips_non_matching_address() {
        let t = DoubleTransform;
        let result = t.transform("/lights/brightness", &Value::Float(0.5));
        assert_eq!(result, None);
    }

    #[test]
    fn transform_handles_nested_glob_pattern() {
        let t = DoubleTransform;
        // ** should match multiple path segments
        let result = t.transform("/sensors/room1/temp", &Value::Int(20));
        assert_eq!(result, Some(Value::Int(40)));
    }

    #[test]
    fn transform_returns_none_for_non_numeric_on_match() {
        let t = DoubleTransform;
        // Address matches but value type is string -- transform returns None (passthrough)
        let result = t.transform("/sensors/name", &Value::String("probe-1".into()));
        assert_eq!(result, None);
    }

    #[test]
    fn passthrough_transform_always_returns_none() {
        let t = PassthroughTransform;
        assert_eq!(t.transform("/anything", &Value::Float(1.0)), None);
        assert_eq!(t.transform("/sensors/temp", &Value::Int(42)), None);
        assert_eq!(t.transform("/a/b/c", &Value::String("hello".into())), None);
    }

    #[test]
    fn clamp_transform_caps_high_value() {
        let t = ClampTransform;
        assert_eq!(
            t.transform("/vol", &Value::Float(1.5)),
            Some(Value::Float(1.0))
        );
    }

    #[test]
    fn clamp_transform_floors_low_value() {
        let t = ClampTransform;
        assert_eq!(
            t.transform("/vol", &Value::Float(-0.3)),
            Some(Value::Float(0.0))
        );
    }

    #[test]
    fn clamp_transform_passes_through_in_range() {
        let t = ClampTransform;
        // Value already in [0, 1] -- returns None (no change)
        assert_eq!(t.transform("/vol", &Value::Float(0.5)), None);
    }

    #[test]
    fn clamp_transform_ignores_non_float() {
        let t = ClampTransform;
        assert_eq!(t.transform("/vol", &Value::Int(5)), None);
    }

    // -- First-match-wins: simulates the SET handler's transform selection --

    /// A chain of transforms where the first match wins, mirroring set.rs logic:
    ///   if let Some(new_value) = transforms.transform(addr, val) { use new_value }
    ///   else { use original }
    struct ChainTransform {
        inner: Vec<Arc<dyn SignalTransform>>,
    }

    impl SignalTransform for ChainTransform {
        fn transform(&self, address: &str, value: &Value) -> Option<Value> {
            for t in &self.inner {
                if let Some(v) = t.transform(address, value) {
                    return Some(v);
                }
            }
            None
        }
    }

    #[test]
    fn chain_first_match_wins() {
        // ClampTransform fires first (clamps 5.0 to 1.0),
        // DoubleTransform would double it but never runs
        let chain = ChainTransform {
            inner: vec![Arc::new(ClampTransform), Arc::new(DoubleTransform)],
        };
        let result = chain.transform("/sensors/level", &Value::Float(5.0));
        assert_eq!(result, Some(Value::Float(1.0)));
    }

    #[test]
    fn chain_falls_through_to_second() {
        // For a non-sensor address, DoubleTransform returns None.
        // ClampTransform returns None for in-range values.
        // Put DoubleTransform first: it skips /lights, then ClampTransform fires.
        let chain = ChainTransform {
            inner: vec![Arc::new(DoubleTransform), Arc::new(ClampTransform)],
        };
        let result = chain.transform("/lights/dim", &Value::Float(2.0));
        assert_eq!(result, Some(Value::Float(1.0)));
    }

    #[test]
    fn chain_all_passthrough() {
        let chain = ChainTransform {
            inner: vec![
                Arc::new(PassthroughTransform),
                Arc::new(PassthroughTransform),
            ],
        };
        let result = chain.transform("/any", &Value::Float(42.0));
        assert_eq!(result, None);
    }

    // -- Router structural tests --

    #[test]
    fn router_accepts_transform() {
        let config = RouterConfig::default();
        let router = Router::new(config).with_transforms(Arc::new(DoubleTransform));
        assert!(router.transforms.is_some());
    }

    #[test]
    fn router_without_transform_has_none() {
        let config = RouterConfig::default();
        let router = Router::new(config);
        assert!(router.transforms.is_none());
    }

    #[test]
    fn router_state_set_bypasses_transform() {
        // Verify that calling state().set() directly does NOT apply transforms.
        // This documents the important design fact: transforms only run in the
        // SET message handler (handlers/set.rs), not in the state store.
        let config = RouterConfig::default();
        let router = Router::new(config).with_transforms(Arc::new(DoubleTransform));
        let writer = "test-session".to_string();

        router
            .state()
            .set(
                "/sensors/temp",
                Value::Float(22.5),
                &writer,
                None,
                false,
                false,
                None,
            )
            .unwrap();

        // Value is 22.5, NOT 45.0 -- state.set() bypasses the transform pipeline
        let stored = router.state().get("/sensors/temp").unwrap();
        assert_eq!(stored, Value::Float(22.5));
    }
}

#[cfg(test)]
mod pod_id_tests {
    use super::*;

    #[test]
    fn default_pod_id_is_a_fresh_uuid_per_router() {
        let a = Router::default();
        let b = Router::default();
        assert_ne!(a.pod_id(), b.pod_id(), "each incarnation gets its own id");
        assert!(
            uuid::Uuid::parse_str(a.pod_id()).is_ok(),
            "default pod id should be a UUID, got {}",
            a.pod_id()
        );
    }

    #[test]
    fn with_pod_id_overrides_the_default() {
        let router = Router::default().with_pod_id("pod-7");
        assert_eq!(router.pod_id(), "pod-7");
    }

    #[test]
    fn internal_clones_share_the_pod_id() {
        let router = Router::default();
        assert_eq!(router.clone_internal().pod_id(), router.pod_id());
        let named = Router::default().with_pod_id(String::from("pod-x"));
        assert_eq!(named.clone_internal().pod_id(), "pod-x");
    }
}

#[cfg(all(test, feature = "websocket"))]
mod bus_inbound_tests {
    use super::*;
    use bytes::Bytes;
    use clasp_core::{PublishMessage, SetMessage, SubscribeOptions, Value};
    use std::sync::atomic::Ordering;
    use tokio::sync::mpsc;

    /// A bus that is not local, so the router treats it as a real cross-pod
    /// bus. The tests feed the inbound channel by hand.
    struct ActiveBus;

    #[async_trait::async_trait]
    impl clasp_bus::SignalBus for ActiveBus {
        async fn publish(&self, _subject: &str, _payload: Bytes) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn subscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn unsubscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        fn is_local(&self) -> bool {
            false
        }
    }

    /// A connection whose transport panics on every send, standing in for any
    /// bug on the delivery path of one signal.
    struct PanickingSender;

    #[async_trait::async_trait]
    impl TransportSender for PanickingSender {
        async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            panic!("injected delivery panic");
        }
        fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            panic!("injected delivery panic");
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            Ok(())
        }
    }

    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn eventually(check: impl Fn() -> bool) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if check() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        check()
    }

    /// Serve `router` on a loopback WebSocket port and wait until its
    /// background tasks (the inbound task among them) have been started.
    async fn serve(router: &Arc<Router>) -> tokio::task::JoinHandle<()> {
        let addr = format!("127.0.0.1:{}", free_port().await);
        let handle = {
            let router = Arc::clone(router);
            tokio::spawn(async move {
                let _ = router.serve_websocket(&addr).await;
            })
        };
        assert!(
            eventually(|| router.background.started.load(Ordering::SeqCst)).await,
            "router did not start serving"
        );
        handle
    }

    async fn stop(router: &Arc<Router>, handle: tokio::task::JoinHandle<()>) {
        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    fn signal(msg: Message) -> clasp_bus::InboundSignal {
        clasp_bus::InboundSignal {
            subject: "clasp.test".to_string(),
            origin: "pod-remote".to_string(),
            payload: codec::encode(&msg).unwrap().to_vec(),
        }
    }

    fn remote_set(address: &str, value: i64, revision: u64) -> clasp_bus::InboundSignal {
        signal(Message::Set(SetMessage {
            address: address.to_string(),
            value: Value::Int(value),
            revision: Some(revision),
            lock: false,
            unlock: false,
            ttl: None,
        }))
    }

    fn remote_event(address: &str) -> clasp_bus::InboundSignal {
        signal(Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: Some(Value::Int(1)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }))
    }

    /// `with_signal_bus` used to spawn the inbound task on the spot, holding a
    /// clone of the state the router had at that moment. `with_journal` then
    /// found the state shared and replaced it, so remote SETs were applied to
    /// a state nothing served.
    #[cfg(feature = "journal")]
    #[tokio::test]
    async fn inbound_set_lands_in_served_state_when_bus_is_wired_before_journal() {
        let (tx, rx) = mpsc::channel(8);
        let router = Arc::new(
            Router::default()
                .with_signal_bus(Arc::new(ActiveBus), rx)
                .with_journal(Arc::new(clasp_journal::MemoryJournal::new(64))),
        );
        assert!(
            router.state().journal().is_some(),
            "the served state carries the journal"
        );
        let handle = serve(&router).await;

        tx.send(remote_set("/state/x", 42, 1)).await.unwrap();

        assert!(
            eventually(|| router.state().get("/state/x") == Some(Value::Int(42))).await,
            "the remote SET never reached the state the router serves"
        );

        stop(&router, handle).await;
    }

    /// The signal bus builder only stores the bus and its receiver. It starts
    /// nothing, so it needs no runtime and cannot capture state that a later
    /// builder replaces.
    #[test]
    fn with_signal_bus_starts_nothing_and_needs_no_runtime() {
        let (_tx, rx) = mpsc::channel(8);
        let router = Router::default().with_signal_bus(Arc::new(ActiveBus), rx);
        assert_eq!(router.background.alive.load(Ordering::SeqCst), 0);
        assert_eq!(
            Arc::strong_count(&router.state),
            1,
            "no task may hold the state before the router is served"
        );
    }

    /// One signal whose delivery panics used to kill the inbound task, after
    /// which the pod received nothing from the bus until restart.
    #[tokio::test]
    async fn panic_while_delivering_one_signal_does_not_deafen_the_pod() {
        let (tx, rx) = mpsc::channel(8);
        let router = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

        // A local subscriber to /boom/** whose transport panics on send.
        router.subscriptions.add(
            crate::subscription::Subscription::new(
                1,
                "s-panic".to_string(),
                "/boom/**",
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
        router.sessions.insert(
            "s-panic".to_string(),
            Arc::new(Session::new(
                Arc::new(PanickingSender),
                "panicker".to_string(),
                vec![],
            )),
        );

        let handle = serve(&router).await;

        tx.send(remote_event("/boom/1")).await.unwrap();
        tx.send(remote_set("/state/after", 7, 1)).await.unwrap();

        assert!(
            eventually(|| router.state().get("/state/after") == Some(Value::Int(7))).await,
            "the pod stopped processing bus signals after one delivery panicked"
        );

        // It keeps surviving panics and keeps delivering.
        tx.send(remote_event("/boom/2")).await.unwrap();
        tx.send(remote_set("/state/after", 8, 2)).await.unwrap();
        assert!(eventually(|| router.state().get("/state/after") == Some(Value::Int(8))).await);

        stop(&router, handle).await;
    }

    /// The inbound task follows the serve lifecycle like the other background
    /// tasks: it ends on stop() and a later serve starts it again on the same
    /// receiver.
    #[tokio::test]
    async fn inbound_task_resumes_when_the_router_is_served_again() {
        let (tx, rx) = mpsc::channel(8);
        let router = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

        let handle = serve(&router).await;
        tx.send(remote_set("/state/x", 1, 1)).await.unwrap();
        assert!(eventually(|| router.state().get("/state/x") == Some(Value::Int(1))).await);

        stop(&router, handle).await;
        assert!(
            eventually(|| router.background.alive.load(Ordering::SeqCst) == 0).await,
            "background tasks should end on stop()"
        );
        assert!(!tx.is_closed(), "the receiver survives stop()");

        let handle = serve(&router).await;
        tx.send(remote_set("/state/x", 2, 2)).await.unwrap();
        assert!(
            eventually(|| router.state().get("/state/x") == Some(Value::Int(2))).await,
            "the pod stayed deaf to the bus after being served again"
        );

        stop(&router, handle).await;
    }

    /// The inbound task is one of the start-once background tasks: several
    /// transports serving one router share a single task.
    #[tokio::test]
    async fn concurrent_serves_start_one_inbound_task() {
        let (_tx, rx) = mpsc::channel::<clasp_bus::InboundSignal>(8);
        let plain = Arc::new(Router::default());
        let bused = Arc::new(Router::default().with_signal_bus(Arc::new(ActiveBus), rx));

        let mut handles = Vec::new();
        for router in [&plain, &plain, &bused, &bused] {
            handles.push(serve(router).await);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;

        let alive = |r: &Arc<Router>| r.background.alive.load(Ordering::SeqCst);
        assert_eq!(
            alive(&bused),
            alive(&plain) + 1,
            "a signal bus adds exactly one background task"
        );

        plain.stop();
        bused.stop();
        for handle in handles {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }
    }
}

#[cfg(all(test, feature = "websocket"))]
mod background_task_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    /// Wait until at least `at_least` background tasks are alive, then let any
    /// straggling duplicates start before reading the settled count.
    async fn settled_alive(tasks: &Arc<BackgroundTasks>, at_least: usize) -> usize {
        let start = std::time::Instant::now();
        while tasks.alive.load(Ordering::SeqCst) < at_least
            && start.elapsed() < Duration::from_secs(3)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        tasks.alive.load(Ordering::SeqCst)
    }

    async fn wait_for_alive(tasks: &Arc<BackgroundTasks>, expected: usize) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if tasks.alive.load(Ordering::SeqCst) == expected {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// The default config enables all three tasks: session cleanup, gesture
    /// flush and state cleanup.
    const ALL_TASKS: usize = 3;

    /// serve_all used to start one set itself and a second through the
    /// WebSocket serve it spawns.
    #[tokio::test]
    async fn serve_all_starts_each_background_task_once() {
        let router = Arc::new(Router::default());
        let tasks = Arc::clone(&router.background);
        // The other fields only exist with their transport features enabled.
        #[allow(clippy::needless_update)]
        let config = MultiProtocolConfig {
            websocket_addr: Some(format!("127.0.0.1:{}", free_port().await)),
            ..Default::default()
        };
        let handle = {
            let router = Arc::clone(&router);
            tokio::spawn(async move { router.serve_all(config).await })
        };

        assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    /// serve_multi used to start one set per transport.
    #[tokio::test]
    async fn serve_multi_starts_each_background_task_once() {
        let router = Arc::new(Router::default());
        let tasks = Arc::clone(&router.background);
        let transports = vec![
            TransportConfig::WebSocket {
                addr: format!("127.0.0.1:{}", free_port().await),
            },
            TransportConfig::WebSocket {
                addr: format!("127.0.0.1:{}", free_port().await),
            },
        ];
        let handle = {
            let router = Arc::clone(&router);
            tokio::spawn(async move { router.serve_multi(transports).await })
        };

        assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    /// Two independent serve calls on one router share one set too.
    #[tokio::test]
    async fn concurrent_serves_share_one_set_of_background_tasks() {
        let router = Arc::new(Router::default());
        let tasks = Arc::clone(&router.background);
        let mut handles = Vec::new();
        for _ in 0..2 {
            let router = Arc::clone(&router);
            let addr = format!("127.0.0.1:{}", free_port().await);
            handles.push(tokio::spawn(
                async move { router.serve_websocket(&addr).await },
            ));
        }

        assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

        router.stop();
        for handle in handles {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }
    }

    /// stop() ends the tasks promptly (the state cleanup task used to sleep up
    /// to a minute before noticing), and serving again starts exactly one new
    /// set rather than none or a second one alongside survivors.
    #[tokio::test]
    async fn background_tasks_stop_with_the_router_and_restart_on_reserve() {
        let router = Arc::new(Router::default());
        let tasks = Arc::clone(&router.background);

        for round in 0..2 {
            let addr = format!("127.0.0.1:{}", free_port().await);
            let handle = {
                let router = Arc::clone(&router);
                tokio::spawn(async move { router.serve_websocket(&addr).await })
            };
            assert_eq!(
                settled_alive(&tasks, ALL_TASKS).await,
                ALL_TASKS,
                "round {round}"
            );

            router.stop();
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
            assert!(
                wait_for_alive(&tasks, 0).await,
                "round {round}: background tasks should exit on stop(), {} still alive",
                tasks.alive.load(Ordering::SeqCst)
            );
        }
    }

    /// Tasks must not outlive a router that is dropped without stop().
    #[tokio::test]
    async fn background_tasks_exit_when_the_router_is_dropped() {
        let router = Router::default();
        let tasks = Arc::clone(&router.background);
        let addr = format!("127.0.0.1:{}", free_port().await);
        let handle = tokio::spawn(async move { router.serve_websocket(&addr).await });
        assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

        // Aborting the serve task drops the router it owns.
        handle.abort();
        let _ = handle.await;
        assert!(
            wait_for_alive(&tasks, 0).await,
            "{} background tasks outlived the router",
            tasks.alive.load(Ordering::SeqCst)
        );
    }

    /// Tasks that the config disables are not started.
    #[tokio::test]
    async fn disabled_background_tasks_are_not_started() {
        let router = Arc::new(Router::new(RouterConfig {
            session_timeout: 0,
            gesture_coalescing: false,
            ..Default::default()
        }));
        let tasks = Arc::clone(&router.background);
        let addr = format!("127.0.0.1:{}", free_port().await);
        let handle = {
            let router = Arc::clone(&router);
            tokio::spawn(async move { router.serve_websocket(&addr).await })
        };

        // Only state cleanup remains.
        assert_eq!(settled_alive(&tasks, 1).await, 1);

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    /// A QUIC-only server used to start no background tasks at all, so
    /// buffered gesture moves were never flushed and nothing was cleaned up.
    #[cfg(feature = "quic")]
    #[tokio::test]
    async fn serve_quic_starts_background_tasks() {
        // Throwaway self-signed localhost certificate and its P-256 key,
        // generated only for this test. They protect nothing.
        const TEST_CERT_DER: &str = "3082015d30820104a00302010202147dfd5cc4717adb89af7a7a3ddec1867363c920ad300a06082a8648ce3d04030230143112301006035504030c096c6f63616c686f73743020170d3236313132343034333130335a180f32313236313033313034333130335a30143112301006035504030c096c6f63616c686f73743059301306072a8648ce3d020106082a8648ce3d03010703420004b6b94bcf6405723b1b8f3d66d788959b9bb9c4bc6ad365929b99c324d07a872334b6d78e0cede29d726a4b31666a808a0bed9285cc981a8a5d2acbe003b03db0a3323030301d0603551d0e041604143707387588037a7667a1e8052d34c9f5c4ca2123300f0603551d130101ff040530030101ff300a06082a8648ce3d040302034700304402200e7fe2e1037b3438f77ee86d3571a2b843a7577250dffde0bdcd9fdc13b2c5bf0220303072e42e4b476bb4b4c7fd77d7dd3cfd96466bc2f20b8c0a633f485c2d05af";
        const TEST_KEY_DER: &str = "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420238528680a22177f292bf1334c655659ab99d0ed064db802b814a57591183890a14403420004b6b94bcf6405723b1b8f3d66d788959b9bb9c4bc6ad365929b99c324d07a872334b6d78e0cede29d726a4b31666a808a0bed9285cc981a8a5d2acbe003b03db0";

        fn unhex(s: &str) -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        }

        let router = Arc::new(Router::default());
        let tasks = Arc::clone(&router.background);
        let port = {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.local_addr().unwrap().port()
        };
        let addr: SocketAddr = format!("127.0.0.1:{}", port).parse().unwrap();
        let handle = {
            let router = Arc::clone(&router);
            tokio::spawn(async move {
                router
                    .serve_quic(addr, unhex(TEST_CERT_DER), unhex(TEST_KEY_DER))
                    .await
            })
        };

        let alive = settled_alive(&tasks, ALL_TASKS).await;
        assert!(
            !handle.is_finished(),
            "QUIC server failed to start: {:?}",
            handle.await
        );
        assert_eq!(alive, ALL_TASKS);

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }
}

#[cfg(test)]
mod session_lifecycle_tests {
    use super::*;
    use bytes::Bytes;
    use clasp_core::{HelloMessage, PublishMessage, SubscribeMessage};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    /// A bus that is not local, so the router tracks interest on it.
    struct ActiveBus;

    #[async_trait::async_trait]
    impl clasp_bus::SignalBus for ActiveBus {
        async fn publish(&self, _subject: &str, _payload: Bytes) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn subscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn unsubscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        fn is_local(&self) -> bool {
            false
        }
    }

    /// The server side of a connection whose peer the test scripts by hand.
    /// Unlike a real client it never answers a close and never hangs up on
    /// its own, like a peer on a dead or half-open link.
    struct PeerSender {
        sent: Arc<parking_lot::Mutex<Vec<Message>>>,
        closes: Arc<AtomicUsize>,
        keepalives: Arc<AtomicUsize>,
        received: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
    }

    #[async_trait::async_trait]
    impl TransportSender for PeerSender {
        async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
            self.try_send(data)
        }
        fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
            if let Ok((msg, _)) = codec::decode(&data) {
                self.sent.lock().push(msg);
            }
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn send_keepalive(&self) -> bool {
            self.keepalives.fetch_add(1, Ordering::SeqCst);
            true
        }
        fn last_received(&self) -> Option<std::time::Instant> {
            *self.received.lock()
        }
    }

    struct PeerReceiver(mpsc::Receiver<TransportEvent>);

    #[async_trait::async_trait]
    impl TransportReceiver for PeerReceiver {
        async fn recv(&mut self) -> Option<TransportEvent> {
            self.0.recv().await
        }
    }

    /// Test handle on one scripted connection.
    struct Peer {
        /// Feeds the router's read loop. `is_closed()` turns true once the
        /// connection task has exited and dropped its receiver.
        inbound: mpsc::Sender<TransportEvent>,
        sent: Arc<parking_lot::Mutex<Vec<Message>>>,
        closes: Arc<AtomicUsize>,
        /// Transport keepalives the router sent this peer.
        keepalives: Arc<AtomicUsize>,
        /// What the transport reports as the last time it heard the peer.
        /// `None` (the default) is a transport that does not track it.
        received: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
    }

    impl Peer {
        /// Open a connection on `router` and complete the handshake.
        async fn connect(router: &Router) -> Self {
            Self::connect_with_token(router, None).await
        }

        /// Open a connection presenting `token` in HELLO and complete the
        /// handshake.
        async fn connect_with_token(router: &Router, token: Option<String>) -> Self {
            Self::connect_with(router, vec![], token).await
        }

        /// Open a connection whose HELLO lists `features` and presents
        /// `token`, and complete the handshake.
        async fn connect_with(
            router: &Router,
            features: Vec<String>,
            token: Option<String>,
        ) -> Self {
            let (inbound, rx) = mpsc::channel(64);
            let sent = Arc::new(parking_lot::Mutex::new(Vec::new()));
            let closes = Arc::new(AtomicUsize::new(0));
            let keepalives = Arc::new(AtomicUsize::new(0));
            let received = Arc::new(parking_lot::Mutex::new(None));
            let sender = PeerSender {
                sent: Arc::clone(&sent),
                closes: Arc::clone(&closes),
                keepalives: Arc::clone(&keepalives),
                received: Arc::clone(&received),
            };
            *router.running.write() = true;
            router.handle_connection(
                Arc::new(sender),
                PeerReceiver(rx),
                "127.0.0.1:1".parse().unwrap(),
            );
            let peer = Self {
                inbound,
                sent,
                closes,
                keepalives,
                received,
            };
            peer.send(Message::Hello(HelloMessage {
                version: 2,
                name: "peer".to_string(),
                features,
                capabilities: None,
                token,
            }))
            .await;
            assert!(
                eventually(|| peer
                    .sent
                    .lock()
                    .iter()
                    .any(|m| matches!(m, Message::Snapshot(_))))
                .await,
                "handshake did not complete"
            );
            peer
        }

        async fn send(&self, msg: Message) {
            self.inbound
                .send(TransportEvent::Data(codec::encode(&msg).unwrap()))
                .await
                .expect("connection task is gone");
        }

        fn publish(address: &str) -> Message {
            Message::Publish(PublishMessage {
                address: address.to_string(),
                signal: None,
                value: Some(clasp_core::Value::Int(1)),
                payload: None,
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            })
        }
    }

    async fn eventually(check: impl Fn() -> bool) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if check() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        check()
    }

    fn router_with_active_bus() -> (Router, mpsc::Sender<clasp_bus::InboundSignal>) {
        let (tx, rx) = mpsc::channel(8);
        let router = Router::default().with_signal_bus(Arc::new(ActiveBus), rx);
        (router, tx)
    }

    /// Give a connection everything a session can hold in the router: a
    /// subscription, its bus interest, and a P2P capability.
    async fn populate(router: &Router, peer: &Peer) {
        peer.send(Message::Subscribe(SubscribeMessage {
            id: 1,
            pattern: "/a/**".to_string(),
            types: vec![],
            options: None,
        }))
        .await;
        peer.send(Peer::publish(clasp_core::P2P_ANNOUNCE)).await;
        assert!(
            eventually(|| router.subscriptions.len() == 1 && router.p2p_capabilities.count() == 1)
                .await
        );
        assert_eq!(router.bus_interest.registration_count().await, 1);
    }

    async fn sweep(router: &Router, timeout: Duration) -> usize {
        evict_idle_sessions(
            timeout,
            &router.sessions,
            &router.subscriptions,
            &router.bus_interest,
            &router.p2p_capabilities,
            &router.presence,
        )
        .await
    }

    /// The idle sweep must release everything the disconnect path releases,
    /// and the connection it evicted must not keep running with a session the
    /// router no longer routes to.
    #[tokio::test]
    async fn idle_sweep_releases_everything_and_ends_the_connection() {
        let (router, _bus) = router_with_active_bus();
        let peer = Peer::connect(&router).await;
        populate(&router, &peer).await;

        // The first pass only asks. Nothing is released yet.
        assert_eq!(sweep(&router, Duration::ZERO).await, 0);
        assert_eq!(pings_sent_to(&peer), 1);
        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 1);
        assert!(!peer.inbound.is_closed());

        // The peer stays silent, so the next pass evicts it.
        assert_eq!(sweep(&router, Duration::ZERO).await, 1);

        assert_eq!(router.sessions.len(), 0);
        assert_eq!(router.subscriptions.len(), 0);
        assert_eq!(router.bus_interest.registration_count().await, 0);
        assert_eq!(
            router.p2p_capabilities.count(),
            0,
            "the idle sweep must unregister P2P capabilities"
        );

        // The peer never answers or hangs up, yet the connection task ends.
        assert!(
            eventually(|| peer.inbound.is_closed()).await,
            "the evicted connection kept running"
        );
        assert!(peer.closes.load(Ordering::SeqCst) >= 1, "transport closed");
        assert!(
            peer.sent
                .lock()
                .iter()
                .any(|m| matches!(m, Message::Error(e) if e.code == 502)),
            "the client is told why it was disconnected"
        );
        // The connection's own teardown ran after the sweep and found nothing
        // left to release; it must not have disturbed anything either.
        assert_eq!(router.sessions.len(), 0);
    }

    /// A client that ignores the CLASP PING (clasp-client 4.5 and earlier,
    /// the WASM client) but whose transport answers the keepalive the probe
    /// also sends (a WebSocket stack answers a WebSocket ping by itself) is
    /// alive, and the sweep keeps it.
    #[tokio::test]
    async fn idle_sweep_keeps_a_session_whose_transport_answers_the_keepalive() {
        let (router, _bus) = router_with_active_bus();
        let peer = Peer::connect(&router).await;
        populate(&router, &peer).await;

        assert_eq!(sweep(&router, Duration::ZERO).await, 0);
        assert_eq!(pings_sent_to(&peer), 1);
        assert_eq!(
            peer.keepalives.load(Ordering::SeqCst),
            1,
            "the probe also asks the transport"
        );

        // The CLASP PING goes unanswered, but the transport hears a reply.
        tokio::time::sleep(Duration::from_millis(2)).await;
        *peer.received.lock() = Some(std::time::Instant::now());

        assert_eq!(sweep(&router, Duration::ZERO).await, 0);
        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 1);
        assert!(!peer.inbound.is_closed());
    }

    /// A normal disconnect goes through the same teardown and leaves nothing.
    #[tokio::test]
    async fn disconnect_releases_everything() {
        let (router, _bus) = router_with_active_bus();
        let peer = Peer::connect(&router).await;
        populate(&router, &peer).await;

        peer.inbound
            .send(TransportEvent::Disconnected { reason: None })
            .await
            .unwrap();

        assert!(eventually(|| router.sessions.is_empty()).await);
        assert!(eventually(|| peer.inbound.is_closed()).await);
        assert_eq!(router.subscriptions.len(), 0);
        assert_eq!(router.p2p_capabilities.count(), 0);
        assert_eq!(router.bus_interest.registration_count().await, 0);
    }

    /// Sessions inside the timeout are left alone, and evicting one session
    /// does not touch another's state.
    #[tokio::test]
    async fn idle_sweep_only_evicts_sessions_past_the_timeout() {
        let (router, _bus) = router_with_active_bus();
        let idle = Peer::connect(&router).await;
        populate(&router, &idle).await;

        assert_eq!(sweep(&router, Duration::from_secs(3600)).await, 0);
        assert_eq!(router.sessions.len(), 1);
        assert!(!idle.inbound.is_closed());

        tokio::time::sleep(Duration::from_millis(300)).await;
        let fresh = Peer::connect(&router).await;
        fresh
            .send(Message::Subscribe(SubscribeMessage {
                id: 1,
                pattern: "/a/**".to_string(),
                types: vec![],
                options: None,
            }))
            .await;
        assert!(eventually(|| router.subscriptions.len() == 2).await);

        // The idle session is probed on one pass and evicted on the next. The
        // fresh one is neither probed nor evicted.
        assert_eq!(sweep(&router, Duration::from_millis(250)).await, 0);
        assert_eq!(pings_sent_to(&idle), 1);
        assert_eq!(pings_sent_to(&fresh), 0);
        assert_eq!(sweep(&router, Duration::from_millis(250)).await, 1);
        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 1);
        assert_eq!(router.bus_interest.registration_count().await, 1);
        assert!(eventually(|| idle.inbound.is_closed()).await);
        assert!(!fresh.inbound.is_closed(), "the active connection stays up");
    }

    /// Idle means no traffic in either direction. A client that only sends
    /// (PUBLISH gets no reply) must not look idle, or the sweep would
    /// disconnect an active publisher.
    #[tokio::test]
    async fn inbound_messages_count_as_activity() {
        let router = Router::default();
        let peer = Peer::connect(&router).await;
        let session = Arc::clone(router.sessions.iter().next().unwrap().value());

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(session.idle_duration() >= Duration::from_millis(300));

        peer.send(Peer::publish("/sensor/reading")).await;
        assert!(
            eventually(|| session.idle_duration() < Duration::from_millis(200)).await,
            "a received message did not refresh the session's activity"
        );
        assert_eq!(sweep(&router, Duration::from_millis(250)).await, 0);
        assert_eq!(pings_sent_to(&peer), 0, "an active session is not probed");
    }

    fn pings_sent_to(peer: &Peer) -> usize {
        peer.sent
            .lock()
            .iter()
            .filter(|m| matches!(m, Message::Ping))
            .count()
    }

    /// A client that is quiet in both directions for longer than the timeout
    /// but is still there, such as a sensor that publishes every ten minutes,
    /// must not be disconnected. The sweep asks before it evicts: it sends a
    /// PING, and a client that answers keeps its session, its subscriptions,
    /// and its next write.
    #[tokio::test]
    async fn idle_client_that_answers_the_probe_keeps_its_session() {
        let (router, _bus) = router_with_active_bus();
        let peer = Peer::connect(&router).await;
        populate(&router, &peer).await;
        let session = Arc::clone(router.sessions.iter().next().unwrap().value());

        // Several sweep intervals pass with the client idle the whole time.
        for round in 1..=3 {
            assert_eq!(sweep(&router, Duration::ZERO).await, 0);
            assert_eq!(pings_sent_to(&peer), round, "the sweep probes the client");
            peer.send(Message::Pong).await;
            assert!(
                eventually(|| !session.idle_probe_unanswered()).await,
                "the PONG did not count as an answer"
            );
        }

        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 1);
        assert_eq!(router.bus_interest.registration_count().await, 1);
        assert_eq!(router.p2p_capabilities.count(), 1);
        assert!(!peer.inbound.is_closed());
        assert!(!peer
            .sent
            .lock()
            .iter()
            .any(|m| matches!(m, Message::Error(e) if e.code == 502)));

        // The write the client makes after its long silence is applied.
        peer.send(Message::Set(clasp_core::SetMessage {
            address: "/sensor/temp".to_string(),
            value: clasp_core::Value::Int(7),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }))
        .await;
        assert!(
            eventually(|| router.state.get("/sensor/temp") == Some(clasp_core::Value::Int(7)))
                .await,
            "the write after the idle gap was lost"
        );
    }

    /// The sweep lists idle sessions first and removes them one by one. A
    /// session that becomes active between the two steps must stay.
    #[tokio::test]
    async fn session_active_again_after_the_scan_is_kept() {
        let (router, _bus) = router_with_active_bus();
        let peer = Peer::connect(&router).await;
        populate(&router, &peer).await;
        let session = Arc::clone(router.sessions.iter().next().unwrap().value());

        // Probed and silent: the next sweep would evict it.
        assert_eq!(sweep(&router, Duration::ZERO).await, 0);
        assert!(session.idle_probe_unanswered());
        let listed = idle_sessions(Duration::ZERO, &router.sessions);
        assert_eq!(listed, vec![session.id.clone()]);

        // The client speaks after it was listed and before it is removed.
        session.touch();

        let evicted = evict_if_still_idle(
            &listed[0],
            Duration::ZERO,
            &router.sessions,
            &router.subscriptions,
            &router.bus_interest,
            &router.p2p_capabilities,
            &router.presence,
        )
        .await;
        assert!(!evicted, "a session that became active was evicted");
        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 1);
        assert!(!peer.inbound.is_closed());
    }

    /// Over a real WebSocket, an evicted client is told why and then sees the
    /// connection end, and the router keeps serving new connections. The
    /// client cannot tell a close frame from a dropped socket here; that the
    /// transport is closed is asserted by
    /// `idle_sweep_releases_everything_and_ends_the_connection`.
    #[cfg(feature = "websocket")]
    #[tokio::test]
    async fn evicted_websocket_client_sees_error_then_close() {
        use clasp_transport::{Transport, WebSocketTransport};

        let router = Arc::new(Router::default());
        let port = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            listener.local_addr().unwrap().port()
        };
        let addr = format!("127.0.0.1:{}", port);
        let handle = {
            let router = Arc::clone(&router);
            let addr = addr.clone();
            tokio::spawn(async move { router.serve_websocket(&addr).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;

        async fn connect(url: &str) -> (impl TransportSender, impl TransportReceiver) {
            let (sender, mut receiver) = WebSocketTransport::connect(url).await.unwrap();
            let hello = Message::Hello(HelloMessage {
                version: 2,
                name: "ws".to_string(),
                features: vec![],
                capabilities: None,
                token: None,
            });
            sender.send(codec::encode(&hello).unwrap()).await.unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if let Some(TransportEvent::Data(data)) = receiver.recv().await {
                        if let Ok((Message::Snapshot(_), _)) = codec::decode(&data) {
                            break;
                        }
                    }
                }
            })
            .await
            .expect("handshake");
            (sender, receiver)
        }

        let url = format!("ws://{}", addr);
        let (_sender, mut receiver) = connect(&url).await;
        assert_eq!(router.session_count(), 1);

        // This raw client never answers the probe the first pass sends.
        assert_eq!(sweep(&router, Duration::ZERO).await, 0);
        assert_eq!(sweep(&router, Duration::ZERO).await, 1);

        let (got_error, closed) = tokio::time::timeout(Duration::from_secs(2), async {
            let mut got_error = false;
            loop {
                match receiver.recv().await {
                    Some(TransportEvent::Data(data)) => {
                        if let Ok((Message::Error(e), _)) = codec::decode(&data) {
                            got_error |= e.code == 502;
                        }
                    }
                    Some(TransportEvent::Disconnected { .. }) | None => return (got_error, true),
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or((false, false));
        assert!(closed, "the evicted connection was not closed");
        assert!(got_error, "the client was not told about the timeout");
        assert_eq!(router.session_count(), 0);

        // The router still accepts and serves a new connection.
        let (_sender2, _receiver2) = connect(&url).await;
        assert_eq!(router.session_count(), 1);

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }

    fn authenticated_router(tokens: &[(&str, &str, Option<Duration>)]) -> Router {
        let cpsk = CpskValidator::new();
        for (token, scopes, ttl) in tokens {
            let mut info = clasp_core::TokenInfo::new(
                token.to_string(),
                clasp_core::security::parse_scopes(scopes).unwrap(),
            );
            if let Some(ttl) = ttl {
                info = info.with_expires_in(*ttl);
            }
            cpsk.register(token.to_string(), info);
        }
        Router::new(RouterConfig {
            security_mode: SecurityMode::Authenticated,
            ..RouterConfig::default()
        })
        .with_validator(cpsk)
    }

    async fn recheck(router: &Router, strikes: &mut std::collections::HashMap<SessionId, u32>) {
        revalidate_session_tokens(
            router.token_validator.as_ref().unwrap(),
            &router.sessions,
            &router.subscriptions,
            &router.bus_interest,
            &router.p2p_capabilities,
            &router.presence,
            strikes,
        )
        .await;
    }

    fn last_error(peer: &Peer) -> Option<u16> {
        peer.sent.lock().iter().rev().find_map(|m| match m {
            Message::Error(e) => Some(e.code),
            _ => None,
        })
    }

    const TOKEN_A: &str = "cpsk_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TOKEN_B: &str = "cpsk_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// Addresses in every SNAPSHOT `peer` has been sent.
    fn snapshot_addresses(peer: &Peer) -> Vec<String> {
        let mut addresses: Vec<String> = peer
            .sent
            .lock()
            .iter()
            .filter_map(|m| match m {
                Message::Snapshot(s) => Some(s.params.iter().map(|p| p.address.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        addresses.sort();
        addresses
    }

    /// A subscription wider than the token's read scope is refused, even when
    /// the scope matches the pattern as if it were an address.
    #[tokio::test]
    async fn a_subscription_wider_than_the_read_scope_is_refused() {
        let router = authenticated_router(&[(TOKEN_A, "read:/public/*", None)]);
        let seed: SessionId = "seed".to_string();
        router
            .state
            .set(
                "/public/x/private",
                clasp_core::Value::Int(1),
                &seed,
                None,
                false,
                false,
                None,
            )
            .unwrap();
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        let subscribe = |id: u32, pattern: &str| {
            Message::Subscribe(clasp_core::SubscribeMessage {
                id,
                pattern: pattern.to_string(),
                types: vec![],
                options: None,
            })
        };

        peer.send(subscribe(1, "/public/**")).await;
        assert!(eventually(|| last_error(&peer) == Some(301)).await);
        assert_eq!(router.subscriptions.len(), 0);
        assert!(snapshot_addresses(&peer).is_empty(), "nothing leaked");

        peer.send(subscribe(2, "/public/*")).await;
        assert!(eventually(|| router.subscriptions.len() == 1).await);
    }

    /// A REPLAY pattern wider than the token's read scope is refused.
    #[cfg(feature = "journal")]
    #[tokio::test]
    async fn a_replay_wider_than_the_read_scope_is_refused() {
        let router = authenticated_router(&[(TOKEN_A, "read:/public/*", None)]);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        let replay = |pattern: &str| {
            Message::Replay(clasp_core::ReplayMessage {
                pattern: pattern.to_string(),
                from: None,
                to: None,
                limit: None,
                types: vec![],
            })
        };
        let refused = |pattern: &str| {
            peer.sent.lock().iter().any(|m| {
                matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(pattern))
            })
        };

        peer.send(replay("/public/**")).await;
        assert!(eventually(|| refused("/public/**")).await);

        peer.send(replay("/public/*")).await;
        peer.send(Message::Ping).await;
        assert!(eventually(|| peer.sent.lock().iter().any(|m| matches!(m, Message::Pong))).await);
        assert!(!refused("/public/*"));
    }

    /// A federation peer may declare only namespaces its read scope covers.
    #[cfg(feature = "federation")]
    #[tokio::test]
    async fn a_namespace_wider_than_the_read_scope_is_refused() {
        let router = authenticated_router(&[(TOKEN_A, "read:/site-a/*", None)]);
        let peer = Peer::connect_with(
            &router,
            vec!["federation".to_string()],
            Some(TOKEN_A.to_string()),
        )
        .await;
        let declare = |pattern: &str| {
            Message::FederationSync(clasp_core::FederationSyncMessage {
                op: clasp_core::FederationOp::DeclareNamespaces,
                patterns: vec![pattern.to_string()],
                revisions: std::collections::HashMap::new(),
                since_revision: None,
                origin: Some("site-a".to_string()),
            })
        };

        peer.send(declare("/site-a/**")).await;
        assert!(eventually(|| last_error(&peer) == Some(403)).await);
        assert_eq!(router.subscriptions.len(), 0);

        peer.send(declare("/site-a/*")).await;
        assert!(eventually(|| router.subscriptions.len() == 1).await);
    }

    fn signal(address: &str, signal_type: clasp_core::SignalType) -> clasp_core::SignalDefinition {
        clasp_core::SignalDefinition {
            address: address.to_string(),
            signal_type,
            datatype: None,
            access: None,
            meta: None,
        }
    }

    fn announce(signals: Vec<clasp_core::SignalDefinition>) -> Message {
        Message::Announce(clasp_core::AnnounceMessage {
            namespace: "/ns".to_string(),
            signals,
            meta: None,
        })
    }

    fn acks(peer: &Peer) -> usize {
        peer.sent
            .lock()
            .iter()
            .filter(|m| matches!(m, Message::Ack(_)))
            .count()
    }

    /// Each announced signal needs a scope that may write it, signal type
    /// included; one without refuses the whole announcement.
    #[tokio::test]
    async fn an_announcement_needs_a_write_scope_for_each_signal() {
        use clasp_core::SignalType;
        let router = authenticated_router(&[(TOKEN_A, "write[param]:/mine/**,read:/**", None)]);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        let refused_at = |address: &str| {
            peer.sent.lock().iter().any(|m| {
                matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(address))
            })
        };

        peer.send(announce(vec![
            signal("/mine/level", SignalType::Param),
            signal("/mine/hit", SignalType::Event),
        ]))
        .await;
        assert!(eventually(|| refused_at("/mine/hit")).await);
        assert_eq!(router.state.signal_count(), 0, "none of it registered");

        peer.send(announce(vec![signal("/theirs/level", SignalType::Param)]))
            .await;
        assert!(eventually(|| refused_at("/theirs/level")).await);

        peer.send(announce(vec![signal("/mine/level", SignalType::Param)]))
            .await;
        assert!(eventually(|| acks(&peer) == 1).await);
        assert_eq!(router.state.signal_count(), 1);
    }

    /// QUERY answers with the announced signals the token may read only.
    #[tokio::test]
    async fn a_query_returns_only_signals_the_token_may_read() {
        use clasp_core::SignalType;
        let router = authenticated_router(&[
            (TOKEN_A, "read:/public/**", None),
            (TOKEN_B, "admin:/**", None),
        ]);
        assert!(router.state.register_signals(vec![
            signal("/public/level", SignalType::Param),
            signal("/secret/level", SignalType::Param),
        ]));
        let addresses = |peer: &Peer| {
            peer.sent.lock().iter().rev().find_map(|m| match m {
                Message::Result(r) => {
                    let mut found: Vec<String> =
                        r.signals.iter().map(|s| s.address.clone()).collect();
                    found.sort();
                    Some(found)
                }
                _ => None,
            })
        };
        let query = Message::Query(clasp_core::QueryMessage {
            pattern: "/**".to_string(),
        });

        let reader = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        reader.send(query.clone()).await;
        assert!(eventually(|| addresses(&reader).is_some()).await);
        assert_eq!(addresses(&reader).unwrap(), vec!["/public/level"]);

        let admin = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
        admin.send(query).await;
        assert!(eventually(|| addresses(&admin).is_some()).await);
        assert_eq!(
            addresses(&admin).unwrap(),
            vec!["/public/level", "/secret/level"]
        );
    }

    /// An announcement past the registry's limit gets ERROR 429.
    #[tokio::test]
    async fn an_announcement_past_the_signal_limit_is_refused() {
        use clasp_core::SignalType;
        let router = Router::new(RouterConfig {
            state_config: crate::state::RouterStateConfig {
                max_signals: Some(1),
                ..Default::default()
            },
            ..RouterConfig::default()
        });
        let peer = Peer::connect(&router).await;

        peer.send(announce(vec![
            signal("/a", SignalType::Param),
            signal("/b", SignalType::Param),
        ]))
        .await;
        assert!(eventually(|| last_error(&peer) == Some(429)).await);
        assert_eq!(router.state.signal_count(), 0);

        peer.send(announce(vec![signal("/a", SignalType::Param)]))
            .await;
        assert!(eventually(|| acks(&peer) == 1).await);
    }

    /// The snapshot that follows WELCOME holds only what the token may read,
    /// by the rule SUBSCRIBE applies: a read or admin scope, not a write
    /// scope. It used to hold every parameter on the router.
    #[tokio::test]
    async fn the_connect_snapshot_holds_only_what_the_token_may_read() {
        let router = authenticated_router(&[
            (TOKEN_A, "read:/public/**,write:/drafts/**", None),
            (TOKEN_B, "admin:/**", None),
        ]);
        let seed: SessionId = "seed".to_string();
        for address in ["/public/a", "/drafts/b", "/secret/c"] {
            router
                .state
                .set(
                    address,
                    clasp_core::Value::Int(1),
                    &seed,
                    None,
                    false,
                    false,
                    None,
                )
                .unwrap();
        }

        let scoped = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        assert_eq!(snapshot_addresses(&scoped), ["/public/a"]);

        let admin = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
        assert_eq!(
            snapshot_addresses(&admin),
            ["/drafts/b", "/public/a", "/secret/c"]
        );
    }

    /// A token revoked after HELLO must stop being served: the session, its
    /// subscriptions and its connection go on the next recheck, and a session
    /// whose token still holds is left alone.
    #[tokio::test]
    async fn a_revoked_token_closes_its_session_on_recheck() {
        let router = authenticated_router(&[
            (TOKEN_A, "read:/**,write:/**", None),
            (TOKEN_B, "read:/**,write:/**", None),
        ]);
        let revoked = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        let kept = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
        revoked
            .send(Message::Subscribe(SubscribeMessage {
                id: 1,
                pattern: "/a/**".to_string(),
                types: vec![],
                options: None,
            }))
            .await;
        assert!(eventually(|| router.subscriptions.len() == 1).await);
        let mut strikes = std::collections::HashMap::new();

        recheck(&router, &mut strikes).await;
        assert_eq!(router.sessions.len(), 2, "valid tokens must not be closed");

        assert!(router.cpsk_validator().unwrap().revoke(TOKEN_A));
        // One failed lookup could be a store error: the session is kept...
        recheck(&router, &mut strikes).await;
        assert_eq!(router.sessions.len(), 2);
        assert_eq!(last_error(&revoked), None);
        // ...and closed when the token is reported invalid again.
        recheck(&router, &mut strikes).await;

        assert_eq!(router.sessions.len(), 1);
        assert_eq!(router.subscriptions.len(), 0);
        assert_eq!(last_error(&revoked), Some(300));
        assert!(eventually(|| revoked.inbound.is_closed()).await);
        assert!(
            revoked.closes.load(Ordering::SeqCst) >= 1,
            "transport closed"
        );
        assert!(!kept.inbound.is_closed());
        assert_eq!(last_error(&kept), None);
    }

    fn set_msg(address: &str) -> Message {
        Message::Set(clasp_core::SetMessage {
            address: address.to_string(),
            value: clasp_core::Value::Int(1),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    fn publish_as(address: &str, signal: Option<SignalType>) -> Message {
        let Message::Publish(mut publish) = Peer::publish(address) else {
            unreachable!()
        };
        publish.signal = signal;
        Message::Publish(publish)
    }

    fn errors(peer: &Peer) -> usize {
        peer.sent
            .lock()
            .iter()
            .filter(|m| matches!(m, Message::Error(_)))
            .count()
    }

    fn published(peer: &Peer) -> Vec<String> {
        peer.sent
            .lock()
            .iter()
            .filter_map(|m| match m {
                Message::Publish(p) => Some(p.address.clone()),
                _ => None,
            })
            .collect()
    }

    // ---- Resumable subscriptions (event log) ----

    fn replay_router(patterns: &[&str]) -> Router {
        Router::new(RouterConfig::default()).with_event_log(Arc::new(
            crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
                patterns: patterns.iter().map(|p| p.to_string()).collect(),
                ..Default::default()
            })
            .unwrap(),
        ))
    }

    fn subscribe_resume(id: u32, pattern: &str, resume: Option<u64>) -> Message {
        Message::Subscribe(SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: Some(clasp_core::SubscribeOptions {
                resume,
                ..Default::default()
            }),
        })
    }

    /// (seq, address) of every LOGGED the peer received, in order.
    fn logged(peer: &Peer) -> Vec<(u64, String)> {
        peer.sent
            .lock()
            .iter()
            .filter_map(|m| match m {
                Message::Logged(l) => Some((l.seq, l.publish.address.clone())),
                _ => None,
            })
            .collect()
    }

    /// The log position in the ACK for subscription `id`, if it came.
    fn resume_ack(peer: &Peer, id: u32) -> Option<u64> {
        peer.sent.lock().iter().find_map(|m| match m {
            Message::Ack(a) if a.correlation_id == Some(id) => a.revision,
            _ => None,
        })
    }

    fn welcome_features(peer: &Peer) -> Vec<String> {
        peer.sent
            .lock()
            .iter()
            .find_map(|m| match m {
                Message::Welcome(w) => Some(w.features.clone()),
                _ => None,
            })
            .expect("welcome")
    }

    #[tokio::test]
    async fn welcome_advertises_resume_only_with_an_event_log() {
        let plain = Peer::connect(&Router::new(RouterConfig::default())).await;
        assert!(!welcome_features(&plain).contains(&"resume".to_string()));
        let logged = Peer::connect(&replay_router(&["/chat/**"])).await;
        assert!(welcome_features(&logged).contains(&"resume".to_string()));
    }

    /// The phase 5 gate: an Event published while a subscriber is
    /// disconnected is delivered when it reconnects with its cursor.
    #[tokio::test]
    async fn a_resumed_subscription_gets_the_events_it_missed() {
        let router = replay_router(&["/chat/**"]);
        let log = Arc::clone(router.event_log.as_ref().unwrap());
        let writer = Peer::connect(&router).await;
        // Published before anyone subscribes: a live start does not get it.
        let before = log.last_seq();
        writer.send(Peer::publish("/chat/0")).await;
        assert!(eventually(|| log.last_seq() == before + 1).await);

        let reader = Peer::connect(&router).await;
        reader
            .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
        assert_eq!(
            resume_ack(&reader, 1),
            Some(before + 1),
            "the ACK gives the position even when nothing was sent"
        );
        writer.send(Peer::publish("/chat/1")).await;
        assert!(eventually(|| logged(&reader).len() == 1).await);
        assert_eq!(logged(&reader)[0].1, "/chat/1");
        let cursor = logged(&reader)[0].0;

        // The reader goes away; three more events are published.
        drop(reader);
        assert!(eventually(|| router.sessions.len() == 1).await);
        writer.send(Peer::publish("/chat/2")).await;
        writer.send(Peer::publish("/lights/1")).await;
        writer.send(Peer::publish("/chat/3")).await;
        assert!(eventually(|| router.event_log.as_ref().unwrap().last_seq() == cursor + 2).await);

        // It comes back with its cursor and gets exactly what it missed.
        let back = Peer::connect(&router).await;
        back.send(subscribe_resume(1, "/chat/**", Some(cursor)))
            .await;
        assert!(eventually(|| resume_ack(&back, 1).is_some()).await);
        assert_eq!(
            logged(&back),
            vec![
                (cursor + 1, "/chat/2".to_string()),
                (cursor + 2, "/chat/3".to_string())
            ]
        );
        assert_eq!(resume_ack(&back, 1), Some(cursor + 2));
        assert_eq!(errors(&back), 0, "no expired cursor");

        // And then live events, still numbered.
        writer.send(Peer::publish("/chat/4")).await;
        assert!(eventually(|| logged(&back).len() == 3).await);
        assert_eq!(logged(&back)[2], (cursor + 3, "/chat/4".to_string()));
    }

    /// Subscriptions that do not ask for resume, and events that are not
    /// logged, are delivered as plain PUBLISH, as before.
    #[tokio::test]
    async fn plain_subscriptions_and_unlogged_events_are_unchanged() {
        let router = replay_router(&["/chat/**"]);
        let plain = Peer::connect(&router).await;
        plain.send(subscribe_resume(1, "/**", None)).await;
        let resumable = Peer::connect(&router).await;
        resumable
            .send(subscribe_resume(1, "/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&resumable, 1).is_some()).await);
        let writer = Peer::connect(&router).await;

        writer.send(Peer::publish("/chat/1")).await;
        writer
            .send(publish_as("/chat/2", Some(SignalType::Stream)))
            .await;
        writer.send(Peer::publish("/lights/1")).await;

        assert!(eventually(|| published(&plain).len() == 3).await);
        assert!(logged(&plain).is_empty());
        assert!(eventually(|| published(&resumable).len() == 2).await);
        assert_eq!(
            logged(&resumable)
                .into_iter()
                .map(|(_, a)| a)
                .collect::<Vec<_>>(),
            vec!["/chat/1".to_string()],
            "only the event on a logged address is LOGGED"
        );
        assert!(
            published(&writer).is_empty() && logged(&writer).is_empty(),
            "no echo"
        );
    }

    /// A PUBLISH inside a BUNDLE is logged like a standalone one.
    #[tokio::test]
    async fn bundled_events_are_logged() {
        let router = replay_router(&["/chat/**"]);
        let reader = Peer::connect(&router).await;
        reader
            .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
        let writer = Peer::connect(&router).await;
        writer
            .send(Message::Bundle(clasp_core::BundleMessage {
                timestamp: None,
                messages: vec![Peer::publish("/chat/1")],
            }))
            .await;
        assert!(eventually(|| logged(&reader).len() == 1).await);
    }

    /// The author of a logged event does not get it back, as with PUBLISH.
    #[tokio::test]
    async fn a_resumable_author_does_not_get_its_own_event_back() {
        let router = replay_router(&["/chat/**"]);
        let author = Peer::connect(&router).await;
        author
            .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&author, 1).is_some()).await);
        let other = Peer::connect(&router).await;
        other
            .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&other, 1).is_some()).await);

        author.send(Peer::publish("/chat/mine")).await;
        assert!(eventually(|| logged(&other).len() == 1).await);
        other.send(Peer::publish("/chat/theirs")).await;
        assert!(eventually(|| !logged(&author).is_empty()).await);
        assert_eq!(
            logged(&author)
                .into_iter()
                .map(|(_, a)| a)
                .collect::<Vec<_>>(),
            vec!["/chat/theirs".to_string()]
        );
    }

    /// After a resumable subscription is removed, the session's other
    /// subscriptions get logged events as plain PUBLISH again.
    #[tokio::test]
    async fn an_unsubscribed_resumable_subscription_stops_getting_logged() {
        let router = replay_router(&["/chat/**"]);
        let reader = Peer::connect(&router).await;
        reader
            .send(subscribe_resume(1, "/chat/**", Some(u64::MAX)))
            .await;
        reader.send(subscribe_resume(2, "/**", None)).await;
        reader
            .send(Message::Unsubscribe(clasp_core::UnsubscribeMessage {
                id: 1,
            }))
            .await;
        // Messages from one session are handled in order, so this ACK means
        // the unsubscribe has been applied.
        reader
            .send(subscribe_resume(3, "/other/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 3).is_some()).await);

        let writer = Peer::connect(&router).await;
        writer.send(Peer::publish("/chat/1")).await;
        assert!(eventually(|| published(&reader).len() == 1).await);
        assert!(logged(&reader).is_empty());
    }

    /// A cursor older than what the log still holds gets a 410 before the
    /// replay, so the client knows it missed events.
    #[tokio::test]
    async fn an_expired_cursor_is_reported() {
        let router = Router::new(RouterConfig::default()).with_event_log(Arc::new(
            crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
                patterns: vec!["/chat/**".into()],
                max_events: 1,
                ..Default::default()
            })
            .unwrap(),
        ));
        let writer = Peer::connect(&router).await;
        let log = Arc::clone(router.event_log.as_ref().unwrap());
        let base = log.last_seq();
        writer.send(Peer::publish("/chat/1")).await;
        writer.send(Peer::publish("/chat/2")).await;
        writer.send(Peer::publish("/chat/3")).await;
        assert!(eventually(|| log.last_seq() == base + 3).await);
        let last = log.last_seq();

        let reader = Peer::connect(&router).await;
        reader
            .send(subscribe_resume(1, "/chat/**", Some(last - 2)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);
        assert_eq!(last_error(&reader), Some(410));
        assert_eq!(logged(&reader), vec![(last, "/chat/3".to_string())]);
    }

    /// Events that reach a session while one of its subscriptions catches
    /// up are sent in sequence order with the replay, not after it.
    #[tokio::test]
    async fn events_held_during_a_catch_up_are_merged_in_order() {
        let router = replay_router(&["/**"]);
        let log = Arc::clone(router.event_log.as_ref().unwrap());
        let reader = Peer::connect(&router).await;
        // A live resumable subscription on /other.
        reader
            .send(subscribe_resume(1, "/other/**", Some(u64::MAX)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 1).is_some()).await);

        let author = "someone".to_string();
        let first = log
            .memory()
            .unwrap()
            .append(&publish_msg("/chat/a"), &author, |e| e.seq)
            .unwrap();
        // An event for /other that, as far as the session knows, arrived
        // during the catch-up below.
        let held = log
            .memory()
            .unwrap()
            .append(&publish_msg("/other/x"), &author, |e| e.clone())
            .unwrap();
        log.memory()
            .unwrap()
            .append(&publish_msg("/chat/b"), &author, |e| e.seq)
            .unwrap();
        let session = router
            .sessions
            .iter()
            .next()
            .map(|e| Arc::clone(e.value()))
            .unwrap();
        session.resume_state().pending = Some(vec![held]);

        reader
            .send(subscribe_resume(2, "/chat/**", Some(first - 1)))
            .await;
        assert!(eventually(|| resume_ack(&reader, 2).is_some()).await);
        let seqs: Vec<u64> = logged(&reader).into_iter().map(|(s, _)| s).collect();
        assert_eq!(seqs, vec![first, first + 1, first + 2]);
        assert!(
            session.resume_state().pending.is_none(),
            "the hold is lifted"
        );
    }

    /// Resuming while events keep arriving: the session gets every logged
    /// event once, in sequence order, across the replay and the live tail.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_catch_up_under_live_traffic_stays_in_order() {
        let router = Router::new(RouterConfig {
            rate_limiting_enabled: false,
            ..Default::default()
        })
        .with_event_log(Arc::new(
            crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
                patterns: vec!["/chat/**".into()],
                ..Default::default()
            })
            .unwrap(),
        ));
        let log = Arc::clone(router.event_log.as_ref().unwrap());
        let writer = Peer::connect(&router).await;
        let start = log.last_seq();
        for i in 0..2000 {
            writer.send(Peer::publish(&format!("/chat/{i}"))).await;
        }
        assert!(eventually(|| log.last_seq() == start + 2000).await);

        let reader = Peer::connect(&router).await;
        let live = tokio::spawn(async move {
            for i in 0..2000 {
                writer.send(Peer::publish(&format!("/chat/live/{i}"))).await;
            }
            writer
        });
        reader
            .send(subscribe_resume(1, "/chat/**", Some(start)))
            .await;
        let _writer = live.await.unwrap();
        assert!(eventually(|| log.last_seq() == start + 4000).await);
        assert!(
            eventually(|| logged(&reader).len() == 4000).await,
            "got {}",
            logged(&reader).len()
        );
        let seqs: Vec<u64> = logged(&reader).into_iter().map(|(s, _)| s).collect();
        let expected: Vec<u64> = (start + 1..=start + 4000).collect();
        assert!(seqs == expected, "out of order or duplicated");
    }

    fn publish_msg(address: &str) -> clasp_core::PublishMessage {
        let Message::Publish(publish) = Peer::publish(address) else {
            unreachable!()
        };
        publish
    }

    /// A sender whose queue is always full.
    struct FullSender;

    #[async_trait::async_trait]
    impl TransportSender for FullSender {
        async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Ok(())
        }
        fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Err(clasp_transport::TransportError::BufferFull)
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            Ok(())
        }
    }

    fn resumable_session(sender: Arc<dyn TransportSender>) -> Arc<Session> {
        let session = Arc::new(Session::new(sender, "s".into(), vec![]));
        session.resume_state().subscriptions.push(
            crate::subscription::Subscription::new(
                1,
                session.id.clone(),
                "/**",
                vec![],
                clasp_core::SubscribeOptions::default(),
            )
            .unwrap(),
        );
        session
    }

    /// A resumable subscriber whose queue is full is disconnected rather
    /// than losing a logged event; a plain one only counts a drop.
    #[tokio::test]
    async fn a_lagging_resumable_subscriber_is_disconnected() {
        let log = crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: vec!["/**".into()],
            ..Default::default()
        })
        .unwrap();
        let event = log
            .memory()
            .unwrap()
            .append(&publish_msg("/a"), &"w".to_string(), |e| e.clone())
            .unwrap();

        let lagging = resumable_session(Arc::new(FullSender));
        handlers::deliver_logged(&lagging, &event, &Bytes::new());
        assert!(!lagging.begin_disconnect(), "already disconnecting");

        let plain = Arc::new(Session::new(Arc::new(FullSender), "p".into(), vec![]));
        handlers::deliver_logged(&plain, &event, &Bytes::new());
        assert!(plain.begin_disconnect(), "one drop does not disconnect");
    }

    /// Holding more events than allowed during a catch-up ends the session.
    #[tokio::test]
    async fn a_catch_up_that_holds_too_much_overflows() {
        let log = crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
            patterns: vec!["/**".into()],
            ..Default::default()
        })
        .unwrap();
        let event = log
            .memory()
            .unwrap()
            .append(&publish_msg("/a"), &"w".to_string(), |e| e.clone())
            .unwrap();
        let session = resumable_session(Arc::new(FullSender));
        session.resume_state().pending = Some(Vec::new());
        for _ in 0..crate::event_log::MAX_PENDING_DURING_CATCH_UP {
            handlers::deliver_logged(&session, &event, &Bytes::new());
        }
        assert!(!session.resume_state().overflowed);
        handlers::deliver_logged(&session, &event, &Bytes::new());
        assert!(session.resume_state().overflowed);
    }

    /// Cursors from an in-memory log mean nothing on another pod.
    #[tokio::test]
    async fn an_in_memory_event_log_is_refused_in_a_cluster() {
        let (_tx, rx) = mpsc::channel(8);
        let router = replay_router(&["/chat/**"]).with_signal_bus(Arc::new(ActiveBus), rx);
        let server = clasp_transport::WebSocketServer::bind("127.0.0.1:0")
            .await
            .unwrap();
        // A router that accepted the configuration would serve forever.
        let err = tokio::time::timeout(Duration::from_secs(5), router.serve_on(server))
            .await
            .expect("serve_on must refuse an in-memory event log in a cluster")
            .unwrap_err();
        assert!(err.to_string().contains("event log"), "{err}");
    }

    /// A write scope limited to signal types holds on every write path: a
    /// SET is a param, a PUBLISH has the type it declares (event if none),
    /// and a BUNDLE with any part outside the scopes is refused whole.
    #[tokio::test]
    async fn write_scopes_limited_to_signal_types_are_enforced() {
        let router = authenticated_router(&[
            (
                TOKEN_A,
                "write[event|stream]:/in/**,write[param]:/mix/**",
                None,
            ),
            (TOKEN_B, "read:/**", None),
        ]);
        let reader = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
        reader
            .send(Message::Subscribe(SubscribeMessage {
                id: 1,
                pattern: "/**".to_string(),
                types: vec![],
                options: None,
            }))
            .await;
        assert!(eventually(|| router.subscriptions.len() == 1).await);
        let writer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;

        // Allowed: each must arrive without an error
        writer.send(set_msg("/mix/a")).await;
        writer.send(publish_as("/in/untyped", None)).await;
        writer
            .send(publish_as("/in/event", Some(SignalType::Event)))
            .await;
        writer
            .send(publish_as("/in/stream", Some(SignalType::Stream)))
            .await;
        writer
            .send(Message::Bundle(clasp_core::BundleMessage {
                timestamp: None,
                messages: vec![
                    set_msg("/mix/bundled"),
                    publish_as("/in/bundled", Some(SignalType::Event)),
                ],
            }))
            .await;
        assert!(eventually(|| router.state().get("/mix/bundled").is_some()).await);
        assert!(eventually(|| published(&reader).len() == 4).await);
        assert!(router.state().get("/mix/a").is_some());
        assert_eq!(errors(&writer), 0, "allowed writes were refused");

        // Refused: a param where only events and streams may go, a type the
        // scope does not list, an event where only params may go
        writer.send(set_msg("/in/a")).await;
        writer
            .send(publish_as("/in/gesture", Some(SignalType::Gesture)))
            .await;
        writer.send(publish_as("/mix/event", None)).await;
        writer
            .send(Message::Bundle(clasp_core::BundleMessage {
                timestamp: None,
                messages: vec![
                    set_msg("/mix/refused"),
                    publish_as("/in/refused", Some(SignalType::Timeline)),
                ],
            }))
            .await;
        let refused = eventually(|| errors(&writer) == 4).await;
        let codes: Vec<(u16, String)> = writer
            .sent
            .lock()
            .iter()
            .filter_map(|m| match m {
                Message::Error(e) => Some((e.code, e.message.clone())),
                _ => None,
            })
            .collect();
        assert!(refused, "expected four refusals, got {codes:?}");
        assert!(router.state().get("/in/a").is_none());
        assert!(router.state().get("/mix/refused").is_none());
        let seen = published(&reader);
        assert_eq!(
            seen.len(),
            4,
            "refused publishes reached a subscriber: {seen:?}"
        );
    }

    /// A token re-registered with different scopes closes the session, so the
    /// client reconnects under the new scopes instead of keeping the old ones.
    #[tokio::test]
    async fn a_token_whose_scopes_changed_closes_its_session() {
        let router = authenticated_router(&[(TOKEN_A, "read:/**,write:/**", None)]);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;

        router.cpsk_validator().unwrap().register(
            TOKEN_A.to_string(),
            clasp_core::TokenInfo::new(
                TOKEN_A.to_string(),
                clasp_core::security::parse_scopes("read:/public/**").unwrap(),
            ),
        );
        recheck(&router, &mut std::collections::HashMap::new()).await;

        assert_eq!(router.sessions.len(), 0);
        assert_eq!(last_error(&peer), Some(301));
        assert!(eventually(|| peer.inbound.is_closed()).await);
    }

    /// A token reported invalid once and valid on the next pass (a store
    /// that failed one lookup) starts over: a later single failure does not
    /// close the session.
    #[tokio::test]
    async fn one_invalid_report_between_valid_ones_keeps_the_session() {
        let router = authenticated_router(&[(TOKEN_A, "read:/**", None)]);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        let cpsk = router.cpsk_validator().unwrap();
        let info = || {
            clasp_core::TokenInfo::new(
                TOKEN_A.to_string(),
                clasp_core::security::parse_scopes("read:/**").unwrap(),
            )
        };
        let mut strikes = std::collections::HashMap::new();

        cpsk.revoke(TOKEN_A);
        recheck(&router, &mut strikes).await;
        cpsk.register(TOKEN_A.to_string(), info());
        recheck(&router, &mut strikes).await;
        cpsk.revoke(TOKEN_A);
        recheck(&router, &mut strikes).await;

        assert_eq!(router.sessions.len(), 1);
        assert!(!peer.inbound.is_closed());
    }

    /// The same scopes in another order are the same grant.
    #[test]
    fn scope_order_does_not_count_as_a_change() {
        let mut session = Session::stub(None);
        session.set_authenticated(
            TOKEN_A.to_string(),
            None,
            clasp_core::security::parse_scopes("read:/a/**,write:/b/**").unwrap(),
        );
        let info = clasp_core::TokenInfo::new(
            TOKEN_A.to_string(),
            clasp_core::security::parse_scopes("write:/b/**,read:/a/**").unwrap(),
        );
        assert_eq!(
            token_recheck_verdict(&session, &ValidationResult::Valid(info)),
            None
        );
    }

    /// A token that expires mid-session closes the session at its expiry,
    /// with no recheck pass involved.
    #[tokio::test]
    async fn a_session_closes_when_its_token_expires() {
        let router = authenticated_router(&[(
            TOKEN_A,
            "read:/**,write:/**",
            Some(Duration::from_millis(300)),
        )])
        .with_token_recheck(Duration::ZERO);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        assert_eq!(router.sessions.len(), 1);

        assert!(eventually(|| peer.inbound.is_closed()).await);
        assert_eq!(router.sessions.len(), 0);
        assert_eq!(last_error(&peer), Some(302));
    }

    /// A token with no expiry never trips the expiry timer.
    #[tokio::test]
    async fn a_token_without_expiry_keeps_its_session() {
        let router = authenticated_router(&[(TOKEN_A, "read:/**", None)]);
        let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!peer.inbound.is_closed());
        assert_eq!(router.sessions.len(), 1);
    }
}

#[cfg(test)]
mod presence_heartbeat_tests {
    use super::*;
    use bytes::Bytes;
    use clasp_presence::{InMemoryPresence, PresenceError, PresenceResult, PresenceStore};

    struct NullSender;

    #[async_trait::async_trait]
    impl TransportSender for NullSender {
        async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Ok(())
        }
        fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Ok(())
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            Ok(())
        }
    }

    /// A store whose heartbeat races a teardown and then fails. While the
    /// heartbeat is in flight the victim session leaves the map and
    /// unregisters, as the connection teardown does; the heartbeat then
    /// re-creates the absent entry, as a real one does, and the call reports
    /// an error anyway (a reply that missed its deadline, or a later chunk
    /// that failed).
    struct TornHeartbeat {
        inner: Arc<InMemoryPresence>,
        sessions: Arc<DashMap<SessionId, Arc<Session>>>,
        victim: String,
    }

    #[async_trait::async_trait]
    impl PresenceStore for TornHeartbeat {
        async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>> {
            self.inner.register(session_id, pod_id).await
        }
        async fn heartbeat(
            &self,
            session_ids: &[String],
            pod_id: &str,
        ) -> PresenceResult<Vec<String>> {
            self.sessions.remove(&self.victim);
            self.inner.unregister(&self.victim, pod_id).await?;
            self.inner.heartbeat(session_ids, pod_id).await?;
            Err(PresenceError::Timeout("reply missed its deadline".into()))
        }
        async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool> {
            self.inner.unregister(session_id, pod_id).await
        }
        async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
            self.inner.find_pod(session_id).await
        }
    }

    #[tokio::test]
    async fn failed_heartbeat_still_removes_an_entry_it_recreated_for_a_closed_session() {
        let inner = Arc::new(InMemoryPresence::new(Duration::from_secs(30)));
        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let session = Arc::new(Session::new(Arc::new(NullSender), "victim".into(), vec![]));
        session.track_presence();
        let victim = session.id.clone();
        sessions.insert(victim.clone(), session);
        inner.register(&victim, "A").await.unwrap();

        let store = TornHeartbeat {
            inner: Arc::clone(&inner),
            sessions: Arc::clone(&sessions),
            victim: victim.clone(),
        };
        let presence = SessionPresence::new(Arc::new(store), "A");
        let bus = crate::bus_interest::BusInterest::new(Arc::new(clasp_bus::LocalSignalBus));
        let mut failing = false;

        presence_heartbeat_pass(
            &presence,
            &sessions,
            &SubscriptionManager::new(),
            &bus,
            &P2PCapabilities::new(),
            &mut failing,
        )
        .await;

        assert!(failing, "the failed heartbeat is reported");
        assert_eq!(
            inner.find_pod(&victim).await.unwrap(),
            None,
            "a closed session must not be left registered to this pod for a full TTL"
        );
    }
}
