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

#[cfg(feature = "journal")]
use clasp_journal::Journal;
#[cfg(feature = "rules")]
use clasp_rules::RulesEngine;
#[cfg(test)]
use clasp_transport::TransportEvent;
use clasp_transport::{TransportReceiver, TransportSender, TransportServer};
use dashmap::DashMap;
use parking_lot::RwLock;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{debug, error, info, warn, Instrument};

#[cfg(feature = "websocket")]
use clasp_transport::WebSocketServer;

#[cfg(feature = "quic")]
use clasp_transport::QuicTransport;

use crate::{
    error::{Result, RouterError},
    gesture::GestureRegistry,
    p2p::P2PCapabilities,
    presence::SessionPresence,
    session::{Session, SessionId},
    state::RouterState,
    subscription::SubscriptionManager,
};
use std::time::Duration;

pub use crate::delivery::{Deliverer, SnapshotFilter, Visibility};

pub mod admin;
mod background;
mod config;
mod hooks;
mod local;
mod presence_heartbeat;
mod serve;
mod teardown;
mod token_recheck;

use background::{BackgroundTaskGuard, BackgroundTasks, BusInbound};
#[cfg(feature = "quic")]
pub use config::QuicServerConfig;
pub use config::{MultiProtocolConfig, RouterConfig, RouterConfigBuilder, TransportConfig};
pub use hooks::{SignalTransform, WriteValidator};
use teardown::{close_evicted, send_close_error, SessionHoldings};
pub use token_recheck::DEFAULT_TOKEN_RECHECK_INTERVAL;

/// Clasp router
pub struct Router {
    /// Shared: every connection task holds it, so a clone is one pointer
    /// rather than a copy of the config's strings for each client.
    config: Arc<RouterConfig>,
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
    #[cfg(feature = "nats")]
    param_kv: crate::param_store::KvOptions,
    /// How often every session's token is validated again, so a revoked
    /// token stops being served. Zero turns the recheck off.
    token_recheck: Duration,
    /// Start-once guard and live count for the background maintenance tasks,
    /// shared across `clone_internal`.
    background: Arc<BackgroundTasks>,
    /// What clients were told no, for every deliverer the router makes.
    refusals: Arc<crate::refusals::Refusals>,
    /// What a new session gets after WELCOME.
    welcome_snapshot: crate::WelcomeSnapshot,
    /// Connections under the `max_sessions` cap, shared across clones.
    connection_slots: Arc<connection_slots::ConnectionSlots>,
    /// Rules engine for server-side automation
    #[cfg(feature = "rules")]
    rules_engine: Option<Arc<parking_lot::Mutex<RulesEngine>>>,
}

impl Router {
    /// Create a new router with the given configuration
    pub fn new(config: RouterConfig) -> Self {
        // At a zero interval no flush task runs, so there is nothing to
        // coalesce with: moves are forwarded as they come.
        let gesture_registry =
            if config.gesture_coalescing && config.gesture_coalesce_interval_ms > 0 {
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
            config: Arc::new(config),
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
            #[cfg(feature = "nats")]
            param_kv: Default::default(),
            token_recheck: DEFAULT_TOKEN_RECHECK_INTERVAL,
            background: Arc::new(BackgroundTasks::default()),
            refusals: Default::default(),
            welcome_snapshot: crate::WelcomeSnapshot::Full,
            connection_slots: Arc::default(),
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

    /// What a new session is sent after WELCOME (see
    /// [`WelcomeSnapshot`](crate::WelcomeSnapshot)).
    pub fn with_welcome_snapshot(mut self, policy: crate::WelcomeSnapshot) -> Self {
        self.welcome_snapshot = policy;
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

    /// The router's state, shared: for tasks that outlive a borrow of the
    /// router, such as persistence and retention.
    pub fn shared_state(&self) -> Arc<RouterState> {
        Arc::clone(&self.state)
    }

    /// The router's delivery path: every frame to a session goes through
    /// it, and each session gets what its scopes and the visibility policy
    /// (see [`set_snapshot_filter`](Self::set_snapshot_filter)) let it see.
    /// Take it after configuring the router; it does not follow a filter
    /// set later.
    pub fn deliverer(&self) -> Deliverer {
        let deliverer = Deliverer::new(
            Arc::clone(&self.sessions),
            Arc::clone(&self.subscriptions),
            Arc::clone(&self.state),
            self.snapshot_filter.clone(),
        )
        .with_rate_limit(self.config.rate_limit())
        .with_max_subscriptions(self.config.max_subscriptions_per_session)
        .with_welcome_snapshot(self.welcome_snapshot)
        .with_refusals(Arc::clone(&self.refusals));
        #[cfg(feature = "rules")]
        let deliverer = deliverer.with_rules(self.rules_engine.clone());
        deliverer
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
            #[cfg(feature = "nats")]
            param_kv: self.param_kv.clone(),
            token_recheck: self.token_recheck,
            background: Arc::clone(&self.background),
            refusals: Arc::clone(&self.refusals),
            welcome_snapshot: self.welcome_snapshot,
            connection_slots: Arc::clone(&self.connection_slots),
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

/// Execute pending actions produced by the rules engine, on this pod only.
///
/// SET actions are applied to state and delivered, PUBLISH actions
/// delivered, each to the subscribers whose scopes and the visibility
/// policy let them see it. Actions carry an origin like "rule:my_rule_id"
/// to prevent re-triggering.
///
/// Nothing is sent to other pods. The router runs the rules a SET or PUBLISH
/// triggers through a path that also puts their results on its signal bus,
/// since only the pod that took the write runs them. This function is for
/// callers that run rules on their own, such as an interval timer, which in
/// a cluster runs on every pod: sending those results across too would
/// repeat each action once per pod. Take `deliverer` from
/// [`Router::deliverer`].
#[cfg(feature = "rules")]
pub fn execute_rule_actions(actions: Vec<clasp_rules::PendingAction>, deliverer: &Deliverer) {
    deliverer.execute_rule_actions(actions);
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

mod connection;
mod connection_slots;
mod idle_sweep;
use idle_sweep::evict_idle_sessions;
#[cfg(test)]
use idle_sweep::{evict_if_still_idle, idle_sessions};

#[cfg(all(test, feature = "federation"))]
mod federation_tests;

#[cfg(all(test, feature = "federation"))]
mod federation_scope_tests;

#[cfg(all(test, feature = "federation"))]
mod federation_write_tests;

#[cfg(test)]
mod egress_harness;

#[cfg(test)]
mod egress_fuzz_tests;
#[cfg(test)]
mod egress_paths_tests;
#[cfg(test)]
mod egress_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(feature = "quic")]
mod quic_serve;
#[cfg(all(test, feature = "quic"))]
mod quic_serve_tests;
#[cfg(test)]
mod rate_limit_tests;

#[cfg(test)]
mod transform_tests;

#[cfg(test)]
mod pod_id_tests;

#[cfg(all(test, feature = "websocket"))]
mod bus_inbound_tests;

#[cfg(all(test, feature = "websocket"))]
mod background_task_tests;

#[cfg(all(test, feature = "mqtt-server", feature = "osc-server"))]
mod adapter_stop_tests;

#[cfg(test)]
mod local_tests;

#[cfg(test)]
mod peer_harness;
#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod scope_tests;
#[cfg(test)]
mod session_lifecycle_tests;
#[cfg(test)]
mod token_recheck_tests;

#[cfg(all(test, feature = "journal"))]
mod replay_tests;

#[cfg(test)]
mod snapshot_chunk_tests;

#[cfg(test)]
mod gesture_session_tests;

#[cfg(test)]
mod scheduled_bundle_tests;

#[cfg(test)]
mod presence_heartbeat_tests;

#[cfg(all(test, feature = "osc-server"))]
mod event_log_serve_tests;
#[cfg(test)]
mod get_correlation_tests;
#[cfg(feature = "nats")]
mod param_kv;
#[cfg(test)]
mod session_id_exposure_tests;
mod wait_stopped;
