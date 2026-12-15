//! Main Clasp client implementation

use bytes::Bytes;
use clasp_core::error::ErrorCode;
use clasp_core::{
    codec, time::ClockSync, BundleMessage, ErrorMessage, GesturePhase, GetMessage, HelloMessage,
    Message, PublishMessage, SetMessage, SignalDefinition, SignalType, SubscribeMessage,
    SubscribeOptions, TimelineData, UnsubscribeMessage, Value, PROTOCOL_VERSION,
};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use dashmap::DashMap;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Notify};

/// The HELLO feature that asks the router for ERROR 201 on a GET miss.
const NOT_FOUND_FEATURE: &str = "notfound";
/// The HELLO feature that asks the router for no ACK to a SET or BUNDLE
/// that succeeds; this client never reads them.
const NO_ACK_FEATURE: &str = "noack";
use tracing::{debug, error, info, warn};

use crate::builder::ClaspBuilder;
use crate::error::{ClientError, Result};
#[cfg(feature = "p2p")]
use crate::p2p;
#[cfg(feature = "p2p")]
use clasp_core::{P2PConfig, P2P_SIGNAL_PREFIX};

/// Subscription callback type
pub type SubscriptionCallback = Box<dyn Fn(Value, &str) + Send + Sync>;

/// The cursor value for a resumable subscription whose log position is not
/// known yet. Sent as the resume option, it asks the router to start from
/// the present.
const CURSOR_UNKNOWN: u64 = u64::MAX;

/// A registered subscription.
struct ClientSubscription {
    pattern: String,
    callback: SubscriptionCallback,
    /// For a resumable subscription, the highest log sequence it has been
    /// given, or `CURSOR_UNKNOWN`. `None` for a plain subscription.
    cursor: Option<AtomicU64>,
    /// `Subscriptions::arrivals` when the subscription was made: it has been
    /// given every param that arrived after. `u64::MAX` until it is set.
    since: AtomicU64,
}

impl ClientSubscription {
    fn resume_option(&self) -> Option<u64> {
        self.cursor.as_ref().map(|c| c.load(Ordering::SeqCst))
    }

    /// Advance the cursor to `seq` if it is new. Returns whether it was.
    fn advance(cursor: &AtomicU64, seq: u64) -> bool {
        cursor
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                (current == CURSOR_UNKNOWN || seq > current).then_some(seq)
            })
            .is_ok()
    }
}

/// The client's subscriptions.
#[derive(Default)]
struct Subscriptions {
    map: DashMap<u32, ClientSubscription>,
    /// The highest LOGGED sequence given to plain subscriptions. A plain
    /// subscription has no cursor of its own; this keeps a catch-up replay
    /// for a resumable subscription from handing it events again.
    logged_high: AtomicU64,
    /// How many param values have been cached, counting each new one.
    arrivals: AtomicU64,
    /// For each cached param, its revision and its place in `arrivals`.
    param_arrivals: DashMap<String, (Option<u64>, u64)>,
}

impl Subscriptions {
    /// Add a subscription. It is put in the map before its `since` is read,
    /// so a value that arrives meanwhile reaches it at worst twice, never
    /// not at all.
    fn insert(&self, id: u32, subscription: ClientSubscription) {
        self.map.insert(id, subscription);
        if let Some(sub) = self.map.get(&id) {
            sub.since
                .store(self.arrivals.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }

    /// Record that the value of `address` cached now is new.
    fn arrived(&self, address: &str, revision: Option<u64>) {
        let order = self.arrivals.fetch_add(1, Ordering::SeqCst) + 1;
        self.param_arrivals
            .insert(address.to_string(), (revision, order));
    }
}

/// A Clasp client
pub struct Clasp {
    url: String,
    name: String,
    features: Vec<String>,
    token: Option<String>,
    reconnect: bool,
    reconnect_interval_ms: u64,

    /// Session ID (set after connect)
    session_id: RwLock<Option<String>>,

    /// Connection state
    connected: Arc<RwLock<bool>>,

    /// Sender for outgoing messages
    sender: RwLock<Option<mpsc::Sender<Bytes>>>,

    /// The connection's transport, so `close` can close it: the receive
    /// task holds a clone of `sender`, so dropping ours does not.
    transport: RwLock<Option<Arc<dyn TransportSender>>>,

    /// Local param cache
    params: Arc<DashMap<String, Value>>,

    /// Subscriptions
    subscriptions: Arc<Subscriptions>,

    /// Subscription ID counter
    next_sub_id: AtomicU32,

    /// Clock synchronization
    clock: RwLock<ClockSync>,

    /// Pending get requests
    pending_gets: Arc<DashMap<String, oneshot::Sender<Option<Value>>>>,

    /// Announced signals (from server)
    signals: Arc<DashMap<String, SignalDefinition>>,

    /// Last error received from server
    last_error: Arc<RwLock<Option<ErrorMessage>>>,

    /// Reconnect attempt counter
    reconnect_attempts: Arc<AtomicU32>,

    /// Max reconnect attempts (0 = unlimited)
    max_reconnect_attempts: u32,

    /// Flag to indicate intentional close (don't reconnect)
    intentionally_closed: Arc<AtomicBool>,

    /// Notify for triggering reconnect
    reconnect_notify: Arc<Notify>,

    /// P2P config (optional, feature-gated)
    #[cfg(feature = "p2p")]
    p2p_config: Option<P2PConfig>,

    /// P2P manager (optional, feature-gated, created after connection)
    #[cfg(feature = "p2p")]
    p2p_manager: Option<Arc<p2p::P2PManager>>,
}

impl Clasp {
    /// Create a new client (use builder for more options)
    pub fn new(
        url: &str,
        name: String,
        features: Vec<String>,
        token: Option<String>,
        reconnect: bool,
        reconnect_interval_ms: u64,
    ) -> Self {
        Self {
            url: url.to_string(),
            name,
            features,
            token,
            reconnect,
            reconnect_interval_ms,
            session_id: RwLock::new(None),
            connected: Arc::new(RwLock::new(false)),
            sender: RwLock::new(None),
            transport: RwLock::new(None),
            params: Arc::new(DashMap::new()),
            subscriptions: Arc::new(Subscriptions::default()),
            next_sub_id: AtomicU32::new(1),
            clock: RwLock::new(ClockSync::new()),
            pending_gets: Arc::new(DashMap::new()),
            signals: Arc::new(DashMap::new()),
            last_error: Arc::new(RwLock::new(None)),
            reconnect_attempts: Arc::new(AtomicU32::new(0)),
            max_reconnect_attempts: 10,
            intentionally_closed: Arc::new(AtomicBool::new(false)),
            reconnect_notify: Arc::new(Notify::new()),
            #[cfg(feature = "p2p")]
            p2p_config: None,
            #[cfg(feature = "p2p")]
            p2p_manager: None,
        }
    }

    /// Set P2P configuration (internal, called by builder)
    #[cfg(feature = "p2p")]
    pub(crate) fn set_p2p_config(&mut self, config: P2PConfig) {
        self.p2p_config = Some(config);
    }

    /// Create a builder
    pub fn builder(url: &str) -> ClaspBuilder {
        ClaspBuilder::new(url)
    }

    /// Connect to server (convenience method)
    pub async fn connect_to(url: &str) -> Result<Self> {
        ClaspBuilder::new(url).connect().await
    }

    /// Internal connect
    pub(crate) async fn do_connect(&mut self) -> Result<()> {
        if *self.connected.read() {
            return Err(ClientError::AlreadyConnected);
        }

        info!("Connecting to {}", self.url);

        // Connect WebSocket
        let (sender, mut receiver) = <WebSocketTransport as Transport>::connect(&self.url).await?;

        // Create send channel
        let (tx, mut rx) = mpsc::channel::<Bytes>(100);
        *self.sender.write() = Some(tx);

        let connected = self.connected.clone();

        // Spawn sender task
        let sender = Arc::new(sender);
        *self.transport.write() = Some(sender.clone());
        let sender_clone = sender.clone();
        tokio::spawn(async move {
            while let Some(data) = rx.recv().await {
                if let Err(e) = sender_clone.send(data).await {
                    error!("Send error: {}", e);
                    break;
                }
            }
        });

        // Send HELLO
        let hello = Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: self.name.clone(),
            features: self.hello_features(),
            capabilities: None,
            token: self.token.clone(),
        });

        self.send_message(&hello).await?;

        // Wait for WELCOME
        loop {
            match receiver.recv().await {
                Some(TransportEvent::Data(data)) => {
                    match codec::decode(&data) {
                        Ok((Message::Welcome(welcome), _)) => {
                            *self.session_id.write() = Some(welcome.session.clone());
                            *connected.write() = true;

                            // Sync clock
                            self.clock.write().process_sync(
                                clasp_core::time::now(),
                                welcome.time,
                                welcome.time,
                                clasp_core::time::now(),
                            );

                            // Initialize P2P manager if configured
                            #[cfg(feature = "p2p")]
                            {
                                if let Some(p2p_config) = self.p2p_config.take() {
                                    let session_id = welcome.session.clone();
                                    // Create channel for P2P signaling
                                    let (signal_tx, mut signal_rx) = mpsc::channel(100);
                                    let p2p_manager =
                                        Arc::new(p2p::P2PManager::new(p2p_config, signal_tx));
                                    p2p_manager.set_session_id(session_id.clone());

                                    // Spawn task to forward P2P signals through client
                                    let sender = self.sender.read().clone();
                                    let p2p_manager_for_task = Arc::clone(&p2p_manager);
                                    if let Some(sender_tx) = sender {
                                        tokio::spawn(async move {
                                            while let Some(msg) = signal_rx.recv().await {
                                                if let Some(encoded) = codec::encode(&msg).ok() {
                                                    if let Err(e) =
                                                        sender_tx.send(encoded.into()).await
                                                    {
                                                        tracing::warn!(
                                                            "Failed to send P2P signal: {}",
                                                            e
                                                        );
                                                        break;
                                                    }
                                                }
                                            }
                                        });
                                    }

                                    // Store P2P manager first
                                    self.p2p_manager = Some(Arc::clone(&p2p_manager));

                                    // Announce P2P capability
                                    let _ = p2p_manager.announce().await;

                                    // Set up P2P subscriptions (after manager is stored)
                                    let _ = self.setup_p2p_subscriptions(&session_id).await;
                                }
                            }

                            info!("Connected, session: {}", welcome.session);
                            break;
                        }
                        Ok((msg, _)) => {
                            debug!("Received during handshake: {:?}", msg);
                        }
                        Err(e) => {
                            warn!("Decode error: {}", e);
                        }
                    }
                }
                Some(TransportEvent::Error(e)) => {
                    return Err(ClientError::ConnectionFailed(e));
                }
                Some(TransportEvent::Disconnected { reason }) => {
                    return Err(ClientError::ConnectionFailed(
                        reason.unwrap_or_else(|| "Disconnected".to_string()),
                    ));
                }
                None => {
                    return Err(ClientError::ConnectionFailed(
                        "Connection closed".to_string(),
                    ));
                }
                _ => {}
            }
        }

        // Reset reconnect state on successful connect
        self.reconnect_attempts.store(0, Ordering::SeqCst);
        self.intentionally_closed.store(false, Ordering::SeqCst);

        // Spawn receiver task
        let params = Arc::clone(&self.params);
        let subscriptions = Arc::clone(&self.subscriptions);
        let pending_gets = Arc::clone(&self.pending_gets);
        let signals = Arc::clone(&self.signals);
        let last_error = Arc::clone(&self.last_error);
        let connected_clone = Arc::clone(&self.connected);
        let reconnect_notify = Arc::clone(&self.reconnect_notify);
        let intentionally_closed = Arc::clone(&self.intentionally_closed);
        let reconnect_enabled = self.reconnect;
        let outbound = self.sender.read().clone();
        #[cfg(feature = "p2p")]
        let p2p_manager = self.p2p_manager.clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                match event {
                    TransportEvent::Data(data) => {
                        if let Ok((msg, _)) = codec::decode(&data) {
                            #[cfg(feature = "p2p")]
                            {
                                // Forward P2P signals to P2P manager (handled in subscription callback)
                                // P2P announce is also handled in subscription
                            }
                            answer_ping(&msg, outbound.as_ref());
                            handle_message(
                                &msg,
                                &params,
                                &subscriptions,
                                &pending_gets,
                                &signals,
                                &last_error,
                            );
                        }
                    }
                    TransportEvent::Disconnected { reason } => {
                        info!("Disconnected: {:?}", reason);
                        *connected_clone.write() = false;

                        // Trigger reconnect if enabled and not intentionally closed
                        if reconnect_enabled && !intentionally_closed.load(Ordering::SeqCst) {
                            reconnect_notify.notify_one();
                        }
                        break;
                    }
                    TransportEvent::Error(e) => {
                        error!("Error: {}", e);
                    }
                    _ => {}
                }
            }
        });

        Ok(())
    }

    /// Start the reconnect loop (call after initial connect)
    pub fn start_reconnect_loop(self: &Arc<Self>) {
        if !self.reconnect {
            return;
        }

        let client = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                // Wait for disconnect notification
                client.reconnect_notify.notified().await;

                if client.intentionally_closed.load(Ordering::SeqCst) {
                    break;
                }

                // Attempt reconnection with exponential backoff
                loop {
                    let attempts = client.reconnect_attempts.fetch_add(1, Ordering::SeqCst);

                    if client.max_reconnect_attempts > 0
                        && attempts >= client.max_reconnect_attempts
                    {
                        error!(
                            "Max reconnect attempts ({}) reached",
                            client.max_reconnect_attempts
                        );
                        break;
                    }

                    // Exponential backoff: base * 1.5^attempts, max 30 seconds
                    let base_ms = client.reconnect_interval_ms;
                    let delay_ms =
                        (base_ms as f64 * 1.5_f64.powi(attempts as i32)).min(30000.0) as u64;

                    info!("Reconnect attempt {} in {}ms", attempts + 1, delay_ms);
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;

                    if client.intentionally_closed.load(Ordering::SeqCst) {
                        break;
                    }

                    // Clone the Arc and get a mutable reference for reconnection
                    // We need to use unsafe or restructure - let's use a different approach
                    match client.try_reconnect().await {
                        Ok(()) => {
                            info!("Reconnected successfully");
                            client.reconnect_attempts.store(0, Ordering::SeqCst);

                            // Resubscribe to all patterns
                            if let Err(e) = client.resubscribe_all().await {
                                warn!("Failed to resubscribe: {}", e);
                            }
                            break;
                        }
                        Err(e) => {
                            warn!("Reconnect failed: {}", e);
                        }
                    }
                }
            }
        });
    }

    /// Internal reconnect attempt
    async fn try_reconnect(&self) -> Result<()> {
        info!("Attempting to reconnect to {}", self.url);

        // Connect WebSocket
        let (sender, mut receiver) = <WebSocketTransport as Transport>::connect(&self.url).await?;

        // Create send channel
        let (tx, mut rx) = mpsc::channel::<Bytes>(100);
        *self.sender.write() = Some(tx);

        // Spawn sender task
        let sender = Arc::new(sender);
        *self.transport.write() = Some(sender.clone());
        let sender_clone = sender.clone();
        tokio::spawn(async move {
            while let Some(data) = rx.recv().await {
                if let Err(e) = sender_clone.send(data).await {
                    error!("Send error: {}", e);
                    break;
                }
            }
        });

        // Send HELLO
        let hello = Message::Hello(HelloMessage {
            version: PROTOCOL_VERSION,
            name: self.name.clone(),
            features: self.hello_features(),
            capabilities: None,
            token: self.token.clone(),
        });

        self.send_message(&hello).await?;

        // Wait for WELCOME with timeout
        let welcome_timeout = Duration::from_secs(10);
        let deadline = tokio::time::Instant::now() + welcome_timeout;

        loop {
            match tokio::time::timeout_at(deadline, receiver.recv()).await {
                Ok(Some(TransportEvent::Data(data))) => match codec::decode(&data) {
                    Ok((Message::Welcome(welcome), _)) => {
                        *self.session_id.write() = Some(welcome.session.clone());
                        *self.connected.write() = true;

                        self.clock.write().process_sync(
                            clasp_core::time::now(),
                            welcome.time,
                            welcome.time,
                            clasp_core::time::now(),
                        );

                        info!("Reconnected, session: {}", welcome.session);
                        break;
                    }
                    Ok((msg, _)) => {
                        debug!("Received during reconnect handshake: {:?}", msg);
                    }
                    Err(e) => {
                        warn!("Decode error during reconnect: {}", e);
                    }
                },
                Ok(Some(TransportEvent::Error(e))) => {
                    return Err(ClientError::ConnectionFailed(e));
                }
                Ok(Some(TransportEvent::Disconnected { reason })) => {
                    return Err(ClientError::ConnectionFailed(
                        reason.unwrap_or_else(|| "Disconnected".to_string()),
                    ));
                }
                Ok(None) => {
                    return Err(ClientError::ConnectionFailed(
                        "Connection closed".to_string(),
                    ));
                }
                Err(_) => {
                    return Err(ClientError::Timeout);
                }
                _ => {}
            }
        }

        // Spawn new receiver task
        let params = Arc::clone(&self.params);
        let subscriptions = Arc::clone(&self.subscriptions);
        let pending_gets = Arc::clone(&self.pending_gets);
        let signals = Arc::clone(&self.signals);
        let last_error = Arc::clone(&self.last_error);
        let connected_clone = Arc::clone(&self.connected);
        let reconnect_notify = Arc::clone(&self.reconnect_notify);
        let intentionally_closed = Arc::clone(&self.intentionally_closed);
        let reconnect_enabled = self.reconnect;
        let outbound = self.sender.read().clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                match event {
                    TransportEvent::Data(data) => {
                        if let Ok((msg, _)) = codec::decode(&data) {
                            answer_ping(&msg, outbound.as_ref());
                            handle_message(
                                &msg,
                                &params,
                                &subscriptions,
                                &pending_gets,
                                &signals,
                                &last_error,
                            );
                        }
                    }
                    TransportEvent::Disconnected { reason } => {
                        info!("Disconnected: {:?}", reason);
                        *connected_clone.write() = false;

                        if reconnect_enabled && !intentionally_closed.load(Ordering::SeqCst) {
                            reconnect_notify.notify_one();
                        }
                        break;
                    }
                    TransportEvent::Error(e) => {
                        error!("Error: {}", e);
                    }
                    _ => {}
                }
            }
        });

        Ok(())
    }

    /// Resubscribe to all existing subscriptions after reconnect
    async fn resubscribe_all(&self) -> Result<()> {
        // Collect subscription info first to avoid lifetime issues with DashMap
        let subs: Vec<(u32, String, Option<u64>)> = self
            .subscriptions
            .map
            .iter()
            .map(|entry| {
                let sub = entry.value();
                (*entry.key(), sub.pattern.clone(), sub.resume_option())
            })
            .collect();

        for (id, pattern, resume) in subs {
            // A resumable subscription asks for what it missed while the
            // connection was down.
            let msg = Message::Subscribe(SubscribeMessage {
                id,
                pattern: pattern.clone(),
                types: vec![],
                options: Some(SubscribeOptions {
                    resume,
                    ..Default::default()
                }),
            });

            self.send_message(&msg).await?;
            debug!("Resubscribed to {} (id: {})", pattern, id);
        }

        Ok(())
    }

    /// Check if connected
    pub fn is_connected(&self) -> bool {
        *self.connected.read()
    }

    /// Get session ID
    pub fn session_id(&self) -> Option<String> {
        self.session_id.read().clone()
    }

    /// Get current server time (microseconds)
    pub fn time(&self) -> u64 {
        self.clock.read().server_time()
    }

    /// Send a raw message
    async fn send_message(&self, message: &Message) -> Result<()> {
        let data = codec::encode(message)?;
        self.send_raw(data).await
    }

    /// Send raw bytes
    async fn send_raw(&self, data: Bytes) -> Result<()> {
        // Clone the sender to avoid holding the lock across await
        let tx = {
            let sender = self.sender.read();
            sender.as_ref().cloned()
        };

        if let Some(tx) = tx {
            tx.send(data)
                .await
                .map_err(|e| ClientError::SendFailed(e.to_string()))?;
            Ok(())
        } else {
            Err(ClientError::NotConnected)
        }
    }

    /// Subscribe to an address pattern
    pub async fn subscribe<F>(&self, pattern: &str, callback: F) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.add_subscription(pattern, None, Box::new(callback))
            .await
    }

    /// Subscribe with a replay cursor, for at-least-once delivery of the
    /// events the router logs.
    ///
    /// On a router that advertises the `resume` feature, events on logged
    /// addresses come with a log sequence. The client keeps the highest one
    /// as this subscription's cursor, sends it when it resubscribes after a
    /// reconnect, and drops any event at or below it, so the callback sees
    /// each logged event once even across disconnects.
    ///
    /// `after` is where to start: `None` starts from the present, `Some(0)`
    /// replays everything the router still holds, and `Some(n)` replays the
    /// events after `n` (a cursor saved from [`cursor`](Self::cursor) by an
    /// earlier run). If the router no longer holds events that old, it sends
    /// ERROR 410 (see [`last_error`](Self::last_error)) and replays what it
    /// has. Events on addresses that are not logged, and every event on a
    /// router without an event log, are delivered as with
    /// [`subscribe`](Self::subscribe).
    pub async fn subscribe_resumable<F>(
        &self,
        pattern: &str,
        after: Option<u64>,
        callback: F,
    ) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        let cursor = AtomicU64::new(after.unwrap_or(CURSOR_UNKNOWN));
        self.add_subscription(pattern, Some(cursor), Box::new(callback))
            .await
    }

    /// The cursor of a resumable subscription: the log sequence of the last
    /// event it was given, or the position the router reported when the
    /// subscription caught up. `None` for a plain subscription, an unknown
    /// id, or before the router has reported a position.
    pub fn cursor(&self, id: u32) -> Option<u64> {
        self.subscriptions
            .map
            .get(&id)?
            .resume_option()
            .filter(|c| *c != CURSOR_UNKNOWN)
    }

    async fn add_subscription(
        &self,
        pattern: &str,
        cursor: Option<AtomicU64>,
        callback: SubscriptionCallback,
    ) -> Result<u32> {
        let id = self.next_sub_id.fetch_add(1, Ordering::SeqCst);
        let resume = cursor.as_ref().map(|c| c.load(Ordering::SeqCst));
        self.subscriptions.insert(
            id,
            ClientSubscription {
                pattern: pattern.to_string(),
                callback,
                cursor,
                since: AtomicU64::new(u64::MAX),
            },
        );

        let msg = Message::Subscribe(SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: Some(SubscribeOptions {
                resume,
                ..Default::default()
            }),
        });

        self.send_message(&msg).await?;

        debug!("Subscribed to {} (id: {})", pattern, id);
        Ok(id)
    }

    /// Shorthand for subscribe
    pub async fn on<F>(&self, pattern: &str, callback: F) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.subscribe(pattern, callback).await
    }

    /// Unsubscribe
    pub async fn unsubscribe(&self, id: u32) -> Result<()> {
        self.subscriptions.map.remove(&id);

        let msg = Message::Unsubscribe(UnsubscribeMessage { id });
        self.send_message(&msg).await?;

        Ok(())
    }

    /// Set a parameter value
    pub async fn set(&self, address: &str, value: impl Into<Value>) -> Result<()> {
        let msg = Message::Set(SetMessage {
            address: address.to_string(),
            value: value.into(),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        });

        self.send_message(&msg).await
    }

    /// Set with lock
    pub async fn set_locked(&self, address: &str, value: impl Into<Value>) -> Result<()> {
        let msg = Message::Set(SetMessage {
            address: address.to_string(),
            value: value.into(),
            revision: None,
            lock: true,
            unlock: false,
            ttl: None,
        });

        self.send_message(&msg).await
    }

    /// Set and unlock (release a previously held lock)
    pub async fn set_unlocked(&self, address: &str, value: impl Into<Value>) -> Result<()> {
        let msg = Message::Set(SetMessage {
            address: address.to_string(),
            value: value.into(),
            revision: None,
            lock: false,
            unlock: true,
            ttl: None,
        });

        self.send_message(&msg).await
    }

    /// Set a parameter value with a per-message TTL
    pub async fn set_with_ttl(
        &self,
        address: &str,
        value: impl Into<Value>,
        ttl: clasp_core::Ttl,
    ) -> Result<()> {
        let msg = Message::Set(SetMessage {
            address: address.to_string(),
            value: value.into(),
            revision: None,
            lock: false,
            unlock: false,
            ttl: Some(ttl),
        });

        self.send_message(&msg).await
    }

    /// The features this client's HELLO lists: the configured ones plus
    /// `notfound`, which asks the router to answer a GET for an address with
    /// no value instead of leaving it to time out, and `noack`, which spares
    /// the router an ACK per SET that nothing here reads. A router that does
    /// not know a feature ignores it.
    fn hello_features(&self) -> Vec<String> {
        let mut features = self.features.clone();
        for wanted in [NOT_FOUND_FEATURE, NO_ACK_FEATURE] {
            if !features.iter().any(|f| f == wanted) {
                features.push(wanted.to_string());
            }
        }
        features
    }

    /// Get current value (cached or request).
    ///
    /// An address with no value fails at once with
    /// `ClientError::Other("no value at ...")` on a router that supports it
    /// (5.0 and later); an older router does not answer, and the call fails
    /// with [`ClientError::Timeout`] after 5 s. Use
    /// [`get_optional`](Self::get_optional) to tell the two apart.
    pub async fn get(&self, address: &str) -> Result<Value> {
        self.get_optional(address)
            .await?
            .ok_or_else(|| ClientError::Other(format!("no value at {}", address)))
    }

    /// Get current value (cached or request), or `None` if the router says
    /// the address has no value (or none this client may see). Routers older
    /// than 5.0 do not answer for such an address, so against them this
    /// fails with [`ClientError::Timeout`] after 5 s instead.
    pub async fn get_optional(&self, address: &str) -> Result<Option<Value>> {
        // Check cache first
        if let Some(value) = self.params.get(address) {
            return Ok(Some(value.clone()));
        }

        // Request from server
        let (tx, rx) = oneshot::channel();
        let address_key = address.to_string();
        self.pending_gets.insert(address_key.clone(), tx);

        let msg = Message::Get(GetMessage {
            address: address.to_string(),
        });
        self.send_message(&msg).await?;

        // Wait for response (with timeout)
        match tokio::time::timeout(std::time::Duration::from_secs(5), rx).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => {
                // Cancelled - remove from pending
                self.pending_gets.remove(&address_key);
                Err(ClientError::Other("Get cancelled".to_string()))
            }
            Err(_) => {
                // Timeout - remove from pending to prevent memory leak
                self.pending_gets.remove(&address_key);
                Err(ClientError::Timeout)
            }
        }
    }

    /// Emit an event
    pub async fn emit(&self, address: &str, payload: impl Into<Value>) -> Result<()> {
        let msg = Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(payload.into()),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: Some(self.time()),
            timeline: None,
        });

        self.send_message(&msg).await
    }

    /// Send stream sample
    pub async fn stream(&self, address: &str, value: impl Into<Value>) -> Result<()> {
        let msg = Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Stream),
            value: Some(value.into()),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: Some(self.time()),
            timeline: None,
        });

        self.send_message(&msg).await
    }

    /// Send gesture input
    ///
    /// Gestures are phased input streams for touch/pen/motion input.
    /// Each gesture has a stable ID and goes through phases:
    /// - `Start`: Begin a new gesture
    /// - `Move`: Update position/state (may be coalesced by router)
    /// - `End`: Complete the gesture normally
    /// - `Cancel`: Abort the gesture
    ///
    /// # Example
    /// ```ignore
    /// // Start a touch gesture
    /// client.gesture("/input/touch", 1, GesturePhase::Start, json!({"x": 0.5, "y": 0.3})).await?;
    ///
    /// // Move updates
    /// client.gesture("/input/touch", 1, GesturePhase::Move, json!({"x": 0.6, "y": 0.4})).await?;
    ///
    /// // End the gesture
    /// client.gesture("/input/touch", 1, GesturePhase::End, json!({"x": 0.7, "y": 0.5})).await?;
    /// ```
    pub async fn gesture(
        &self,
        address: &str,
        id: u32,
        phase: GesturePhase,
        payload: impl Into<Value>,
    ) -> Result<()> {
        let msg = Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Gesture),
            value: None,
            payload: Some(payload.into()),
            samples: None,
            rate: None,
            id: Some(id),
            phase: Some(phase),
            timestamp: Some(self.time()),
            timeline: None,
        });

        self.send_message(&msg).await
    }

    /// Publish timeline automation
    ///
    /// Timelines are pre-computed automation curves with keyframes.
    /// Once published, timelines are immutable - to modify, publish a new one.
    ///
    /// # Arguments
    /// * `address` - The parameter address this timeline controls
    /// * `timeline` - The timeline data with keyframes
    ///
    /// # Example
    /// ```ignore
    /// use clasp_core::{TimelineData, TimelineKeyframe, EasingType, Value};
    ///
    /// let timeline = TimelineData::new(vec![
    ///     TimelineKeyframe { time: 0, value: Value::Float(0.0), easing: EasingType::Linear, bezier: None },
    ///     TimelineKeyframe { time: 1_000_000, value: Value::Float(1.0), easing: EasingType::EaseOut, bezier: None },
    /// ]);
    ///
    /// client.timeline("/lights/master/dimmer", timeline).await?;
    /// ```
    pub async fn timeline(&self, address: &str, timeline_data: TimelineData) -> Result<()> {
        let msg = Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Timeline),
            value: None,
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: Some(self.time()),
            timeline: Some(timeline_data),
        });

        self.send_message(&msg).await
    }

    /// Send atomic bundle
    pub async fn bundle(&self, messages: Vec<Message>) -> Result<()> {
        let msg = Message::Bundle(BundleMessage {
            timestamp: None,
            messages,
        });

        self.send_message(&msg).await
    }

    /// Send scheduled bundle
    pub async fn bundle_at(&self, messages: Vec<Message>, time: u64) -> Result<()> {
        let msg = Message::Bundle(BundleMessage {
            timestamp: Some(time),
            messages,
        });

        self.send_message(&msg).await
    }

    /// Get cached param value
    pub fn cached(&self, address: &str) -> Option<Value> {
        self.params.get(address).map(|v| v.clone())
    }

    /// Close connection.
    /// Disables auto-reconnect and closes the connection.
    pub async fn close(&self) {
        self.intentionally_closed.store(true, Ordering::SeqCst);
        *self.connected.write() = false;
        *self.sender.write() = None;
        let transport = self.transport.write().take();
        if let Some(transport) = transport {
            let _ = transport.close().await;
        }
    }

    /// Get all announced signals
    pub fn signals(&self) -> Vec<SignalDefinition> {
        self.signals.iter().map(|e| e.value().clone()).collect()
    }

    /// Query signals matching a pattern
    pub fn query_signals(&self, pattern: &str) -> Vec<SignalDefinition> {
        self.signals
            .iter()
            .filter(|e| clasp_core::address::glob_match(pattern, e.key()))
            .map(|e| e.value().clone())
            .collect()
    }

    /// Get the last error received from server
    pub fn last_error(&self) -> Option<ErrorMessage> {
        self.last_error.read().clone()
    }

    /// Clear the last error
    pub fn clear_error(&self) {
        *self.last_error.write() = None;
    }

    /// Set up P2P subscriptions (internal, called after P2P manager is created)
    #[cfg(feature = "p2p")]
    async fn setup_p2p_subscriptions(&self, session_id: &str) -> Result<()> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            let signal_address = format!("{}{}", P2P_SIGNAL_PREFIX, session_id);
            let p2p_manager_signal = Arc::clone(p2p_manager);

            // Subscribe to P2P signals
            let _ = self
                .subscribe(&signal_address, move |value, address| {
                    let p2p = Arc::clone(&p2p_manager_signal);
                    let address = address.to_string(); // Clone the address string
                    tokio::spawn(async move {
                        if let Err(e) = p2p.handle_signal(&address, &value).await {
                            tracing::debug!("P2P signal handling error: {}", e);
                        }
                    });
                })
                .await?;

            // Subscribe to P2P announce
            let p2p_manager_announce = Arc::clone(p2p_manager);
            let _ = self
                .subscribe(clasp_core::P2P_ANNOUNCE, move |value, _| {
                    p2p_manager_announce.handle_announce(&value);
                })
                .await?;
        }
        Ok(())
    }

    /// Connect to a peer via P2P (requires p2p feature)
    #[cfg(feature = "p2p")]
    pub async fn connect_to_peer(&self, peer_session_id: &str) -> Result<()> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.connect_to_peer(peer_session_id).await
        } else {
            Err(ClientError::Other(
                "P2P not configured. Use builder.p2p_config() to enable.".to_string(),
            ))
        }
    }

    /// Set P2P event callback (requires p2p feature)
    #[cfg(feature = "p2p")]
    pub fn on_p2p_event<F>(&self, callback: F)
    where
        F: Fn(p2p::P2PEvent) + Send + Sync + 'static,
    {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.on_event(callback);
        }
    }

    /// Check if peer is connected via P2P (requires p2p feature)
    #[cfg(feature = "p2p")]
    pub fn is_peer_connected(&self, peer_session_id: &str) -> bool {
        self.p2p_manager
            .as_ref()
            .map(|p2p| p2p.is_peer_connected(peer_session_id))
            .unwrap_or(false)
    }

    /// Send data to a peer via P2P (requires p2p feature)
    ///
    /// Returns `SendResult::P2P` if sent via direct P2P, `SendResult::Relay` if sent via server.
    /// Behavior depends on the current routing mode and connection state.
    #[cfg(feature = "p2p")]
    pub async fn send_p2p(
        &self,
        peer_session_id: &str,
        data: bytes::Bytes,
        reliable: bool,
    ) -> Result<p2p::SendResult> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager
                .send_to_peer(peer_session_id, data, reliable)
                .await
        } else {
            Err(ClientError::Other(
                "P2P not configured. Use builder.p2p_config() to enable.".to_string(),
            ))
        }
    }

    /// Set P2P routing mode (requires p2p feature)
    ///
    /// - `RoutingMode::PreferP2P` (default): Try P2P first, fall back to relay
    /// - `RoutingMode::P2POnly`: Only use P2P, fail if unavailable
    /// - `RoutingMode::ServerOnly`: Never use P2P, always relay
    #[cfg(feature = "p2p")]
    pub fn set_p2p_routing_mode(&self, mode: clasp_core::p2p::RoutingMode) {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.set_routing_mode(mode);
        }
    }

    /// Get current P2P routing mode (requires p2p feature)
    #[cfg(feature = "p2p")]
    pub fn p2p_routing_mode(&self) -> clasp_core::p2p::RoutingMode {
        self.p2p_manager
            .as_ref()
            .map(|p2p| p2p.routing_mode())
            .unwrap_or_default()
    }
}

/// Answer a server PING with a PONG on the connection's send queue.
///
/// A router sends PING to ask an idle client whether it is still there and
/// disconnects one that stays silent, so a client that is only quiet must
/// answer. If the queue is full the client is busy sending, and that traffic
/// already shows the router it is alive.
fn answer_ping(msg: &Message, outbound: Option<&mpsc::Sender<Bytes>>) {
    if !matches!(msg, Message::Ping) {
        return;
    }
    if let (Some(outbound), Ok(pong)) = (outbound, codec::encode(&Message::Pong)) {
        let _ = outbound.try_send(pong);
    }
}

/// The value a PUBLISH carries to subscription callbacks.
fn publish_value(pub_msg: &PublishMessage) -> Value {
    pub_msg
        .value
        .clone()
        .or_else(|| pub_msg.payload.clone())
        .unwrap_or(Value::Null)
}

/// Handle incoming message
fn handle_message(
    msg: &Message,
    params: &Arc<DashMap<String, Value>>,
    subscriptions: &Arc<Subscriptions>,
    pending_gets: &Arc<DashMap<String, oneshot::Sender<Option<Value>>>>,
    signals: &Arc<DashMap<String, SignalDefinition>>,
    last_error: &Arc<RwLock<Option<ErrorMessage>>>,
) {
    match msg {
        Message::Set(set) => {
            // Update cache
            params.insert(set.address.clone(), set.value.clone());
            subscriptions.arrived(&set.address, set.revision);

            // Notify subscribers
            for entry in subscriptions.map.iter() {
                let sub = entry.value();
                if clasp_core::address::glob_match(&sub.pattern, &set.address) {
                    (sub.callback)(set.value.clone(), &set.address);
                }
            }
        }

        Message::Snapshot(snapshot) => {
            for param in &snapshot.params {
                // A snapshot repeats what the client may already hold: the
                // one after WELCOME and the one each SUBSCRIBE gets both hold
                // values older subscriptions were given. Those go only to
                // subscriptions made since the value arrived.
                let held = subscriptions
                    .param_arrivals
                    .get(&param.address)
                    .map(|entry| *entry);
                let arrived_at = held
                    .filter(|(revision, _)| *revision == Some(param.revision))
                    .filter(|_| {
                        params.get(&param.address).is_some_and(|value| {
                            crate::same_value::same_value(&value, &param.value)
                        })
                    })
                    .map(|(_, order)| order);
                // After the notifications below, every subscription has it.
                params.insert(param.address.clone(), param.value.clone());
                subscriptions.arrived(&param.address, Some(param.revision));

                // Complete pending gets
                if let Some((_, tx)) = pending_gets.remove(&param.address) {
                    let _ = tx.send(Some(param.value.clone()));
                }

                // Notify subscribers
                for entry in subscriptions.map.iter() {
                    let sub = entry.value();
                    if arrived_at.is_some_and(|order| sub.since.load(Ordering::SeqCst) < order) {
                        continue;
                    }
                    if clasp_core::address::glob_match(&sub.pattern, &param.address) {
                        (sub.callback)(param.value.clone(), &param.address);
                    }
                }
            }
        }

        Message::Publish(pub_msg) => {
            #[cfg(feature = "p2p")]
            {
                // Check if this is a P2P signal or announce - handle before regular subscriptions
                if pub_msg.address.starts_with(clasp_core::P2P_SIGNAL_PREFIX) {
                    // P2P signals will be handled by subscription callbacks
                    // (they're subscribed to automatically when P2P manager is created)
                } else if pub_msg.address == clasp_core::P2P_ANNOUNCE {
                    // P2P announce will be handled by subscription callback
                }
            }

            // Notify subscribers
            let value = publish_value(pub_msg);
            for entry in subscriptions.map.iter() {
                let sub = entry.value();
                if clasp_core::address::glob_match(&sub.pattern, &pub_msg.address) {
                    (sub.callback)(value.clone(), &pub_msg.address);
                }
            }
        }

        Message::Logged(logged) => {
            let pub_msg = &logged.publish;
            let value = publish_value(pub_msg);
            let new_to_plain = logged.seq > subscriptions.logged_high.load(Ordering::SeqCst);
            for entry in subscriptions.map.iter() {
                let sub = entry.value();
                if !clasp_core::address::glob_match(&sub.pattern, &pub_msg.address) {
                    continue;
                }
                let deliver = match &sub.cursor {
                    Some(cursor) => ClientSubscription::advance(cursor, logged.seq),
                    None => new_to_plain,
                };
                if deliver {
                    (sub.callback)(value.clone(), &pub_msg.address);
                }
            }
            subscriptions
                .logged_high
                .fetch_max(logged.seq, Ordering::SeqCst);
        }

        // A router that knows the `notfound` feature answers a GET for an
        // address with no value with ERROR 201. It is the reply to that GET,
        // not a failure, so it fails only that GET and is not logged.
        Message::Error(error)
            if error.code == ErrorCode::AddressNotFound as u16 && error.address.is_some() =>
        {
            let address = error.address.as_deref().unwrap_or_default();
            match pending_gets.remove(address) {
                Some((_, tx)) => {
                    let _ = tx.send(None);
                }
                None => debug!("No value at {} (its GET already ended)", address),
            }
        }

        Message::Error(error) => {
            // Log the error and store it for retrieval
            warn!(
                "Server error {}: {} (address: {:?})",
                error.code, error.message, error.address
            );
            *last_error.write() = Some(error.clone());
        }

        Message::Ack(ack) => {
            // The ACK that ends a resumable subscription's catch-up carries
            // the log position it has reached.
            if let (Some(id), Some(position)) = (ack.correlation_id, ack.revision) {
                if let Some(sub) = subscriptions.map.get(&id) {
                    if let Some(cursor) = &sub.cursor {
                        if ack.address.as_deref() == Some(sub.pattern.as_str()) {
                            ClientSubscription::advance(cursor, position);
                        }
                    }
                }
            }
            debug!(
                "Received ACK for {:?} (revision: {:?})",
                ack.address, ack.revision
            );
        }

        Message::Announce(announce) => {
            // Store announced signals
            for signal in &announce.signals {
                debug!("Received signal announcement: {}", signal.address);
                signals.insert(signal.address.clone(), signal.clone());
            }
        }

        Message::Sync(sync) => {
            // Process clock sync response
            // Note: This handles sync messages from server with t2/t3 filled in
            if let (Some(t2), Some(t3)) = (sync.t2, sync.t3) {
                debug!("Clock sync: t1={}, t2={}, t3={}", sync.t1, t2, t3);
                // Clock sync is processed through ClockSync::process_sync
                // but we don't have access to the clock here.
                // For now, log it. A more complete implementation would
                // use a channel to send sync data back to the main client.
            }
        }

        Message::Result(result) => {
            // Handle query results
            debug!("Received result with {} signals", result.signals.len());
            // Store any returned signals
            for signal in &result.signals {
                signals.insert(signal.address.clone(), signal.clone());
            }
        }

        // Messages that are typically client-initiated, not expected from server
        Message::Hello(_)
        | Message::Welcome(_)
        | Message::Subscribe(_)
        | Message::Unsubscribe(_)
        | Message::Get(_)
        | Message::Query(_)
        | Message::Replay(_)
        | Message::FederationSync(_) => {
            debug!("Received unexpected client-type message: {:?}", msg);
        }

        // Bundle: process contained messages recursively
        Message::Bundle(bundle) => {
            for inner_msg in &bundle.messages {
                handle_message(
                    inner_msg,
                    params,
                    subscriptions,
                    pending_gets,
                    signals,
                    last_error,
                );
            }
        }

        // Ping/Pong for keep-alive. The receiver task answers a PING with
        // `answer_ping` before it gets here.
        Message::Ping => {
            debug!("Received PING from server");
        }

        Message::Pong => {
            debug!("Received PONG from server");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::{AckMessage, LoggedMessage};
    use parking_lot::Mutex;

    struct Harness {
        subscriptions: Arc<Subscriptions>,
        params: Arc<DashMap<String, Value>>,
        pending_gets: Arc<DashMap<String, oneshot::Sender<Option<Value>>>>,
        signals: Arc<DashMap<String, SignalDefinition>>,
        last_error: Arc<RwLock<Option<ErrorMessage>>>,
        seen: Arc<Mutex<Vec<(u32, String)>>>,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                subscriptions: Arc::new(Subscriptions::default()),
                params: Arc::new(DashMap::new()),
                pending_gets: Arc::new(DashMap::new()),
                signals: Arc::new(DashMap::new()),
                last_error: Arc::new(RwLock::new(None)),
                seen: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// Register subscription `id`; `cursor` makes it resumable.
        fn subscribe(&self, id: u32, pattern: &str, cursor: Option<u64>) {
            let seen = Arc::clone(&self.seen);
            self.subscriptions.insert(
                id,
                ClientSubscription {
                    pattern: pattern.to_string(),
                    callback: Box::new(move |_, address| {
                        seen.lock().push((id, address.to_string()))
                    }),
                    cursor: cursor.map(AtomicU64::new),
                    since: AtomicU64::new(u64::MAX),
                },
            );
        }

        fn receive(&self, msg: Message) {
            handle_message(
                &msg,
                &self.params,
                &self.subscriptions,
                &self.pending_gets,
                &self.signals,
                &self.last_error,
            );
        }

        fn logged(&self, seq: u64, address: &str) {
            self.receive(Message::Logged(LoggedMessage {
                seq,
                publish: PublishMessage {
                    address: address.to_string(),
                    signal: Some(SignalType::Event),
                    value: None,
                    payload: Some(Value::Int(seq as i64)),
                    samples: None,
                    rate: None,
                    id: None,
                    phase: None,
                    timestamp: None,
                    timeline: None,
                },
            }));
        }

        fn ack(&self, id: u32, address: &str, position: u64) {
            self.receive(Message::Ack(AckMessage {
                address: Some(address.to_string()),
                revision: Some(position),
                locked: None,
                holder: None,
                correlation_id: Some(id),
            }));
        }

        fn cursor(&self, id: u32) -> Option<u64> {
            self.subscriptions.map.get(&id).unwrap().resume_option()
        }

        fn snapshot(&self, params: &[(&str, Value, u64)]) {
            self.receive(Message::Snapshot(clasp_core::SnapshotMessage {
                params: params
                    .iter()
                    .map(|(address, value, revision)| clasp_core::ParamValue {
                        address: address.to_string(),
                        value: value.clone(),
                        revision: *revision,
                        writer: None,
                        timestamp: None,
                    })
                    .collect(),
            }));
        }

        fn set(&self, address: &str, value: Value, revision: u64) {
            self.receive(Message::Set(SetMessage {
                address: address.to_string(),
                value,
                revision: Some(revision),
                lock: false,
                unlock: false,
                ttl: None,
            }));
        }

        fn take(&self) -> Vec<(u32, String)> {
            std::mem::take(&mut *self.seen.lock())
        }
    }

    fn at(id: u32, address: &str) -> (u32, String) {
        (id, address.to_string())
    }

    /// The snapshot after WELCOME and the one a SUBSCRIBE gets can both hold
    /// a value; a subscription made before either is given it once.
    #[test]
    fn a_subscription_made_before_the_connect_snapshot_gets_each_value_once() {
        let h = Harness::new();
        h.subscribe(1, "/a/**", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        assert_eq!(h.take(), vec![at(1, "/a/x")]);
    }

    #[test]
    fn a_new_subscription_gets_values_an_older_one_already_had() {
        let h = Harness::new();
        h.subscribe(1, "/a/**", None);
        h.set("/a/x", Value::Int(1), 3);
        h.subscribe(2, "/a/x", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        assert_eq!(h.take(), vec![at(1, "/a/x"), at(2, "/a/x")]);
    }

    /// A value repeated for one new subscription is not repeated to it again
    /// when the next new subscription's snapshot holds it too.
    #[test]
    fn a_repeated_value_reaches_each_new_subscription_once() {
        let h = Harness::new();
        h.subscribe(1, "/a/**", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        h.subscribe(2, "/a/x", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        h.subscribe(3, "/a/*", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        assert_eq!(h.take(), vec![at(1, "/a/x"), at(2, "/a/x"), at(3, "/a/x")]);
    }

    #[test]
    fn a_new_revision_goes_to_every_subscription() {
        let h = Harness::new();
        h.subscribe(1, "/a/**", None);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        h.snapshot(&[("/a/x", Value::Int(2), 4)]);
        // The same value written again, perhaps while the client was away.
        h.snapshot(&[("/a/x", Value::Int(2), 5)]);
        assert_eq!(h.take().len(), 3);
    }

    /// A router that restarted counts revisions from the start again.
    #[test]
    fn a_different_value_at_the_same_revision_goes_to_every_subscription() {
        let h = Harness::new();
        h.subscribe(1, "/a/**", None);
        h.snapshot(&[("/a/x", Value::Int(1), 1)]);
        h.snapshot(&[("/a/x", Value::Float(1.0), 1)]);
        h.snapshot(&[("/a/x", Value::Int(5), 1)]);
        assert_eq!(h.take().len(), 3);
        assert_eq!(*h.params.get("/a/x").unwrap(), Value::Int(5));
    }

    /// A subscription added while values arrive is never left without one:
    /// until its start is recorded, nothing is skipped for it.
    #[test]
    fn a_subscription_not_yet_dated_skips_nothing() {
        let h = Harness::new();
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        h.subscribe(1, "/a/**", None);
        h.subscriptions
            .map
            .get(&1)
            .unwrap()
            .since
            .store(u64::MAX, Ordering::SeqCst);
        h.snapshot(&[("/a/x", Value::Int(1), 3)]);
        assert_eq!(h.take(), vec![at(1, "/a/x")]);
    }

    #[test]
    fn a_resumable_subscription_drops_events_at_or_below_its_cursor() {
        let h = Harness::new();
        h.subscribe(1, "/chat/**", Some(5));
        h.logged(5, "/chat/a");
        h.logged(6, "/chat/b");
        h.logged(6, "/chat/b");
        h.logged(4, "/chat/c");
        h.logged(7, "/lights/1");
        assert_eq!(h.take(), vec![(1, "/chat/b".to_string())]);
        assert_eq!(h.cursor(1), Some(6), "an unmatched address leaves it");
    }

    #[test]
    fn a_cursor_starting_from_the_present_takes_the_first_sequence() {
        let h = Harness::new();
        h.subscribe(1, "/chat/**", Some(CURSOR_UNKNOWN));
        h.logged(40, "/chat/a");
        h.logged(41, "/chat/b");
        assert_eq!(h.take().len(), 2);
        assert_eq!(h.cursor(1), Some(41));
    }

    #[test]
    fn the_catch_up_ack_moves_the_cursor_forward_only() {
        let h = Harness::new();
        h.subscribe(1, "/chat/**", Some(CURSOR_UNKNOWN));
        h.ack(1, "/chat/**", 30);
        assert_eq!(h.cursor(1), Some(30), "a position with nothing sent");
        h.ack(1, "/chat/**", 20);
        assert_eq!(h.cursor(1), Some(30));
        h.logged(30, "/chat/a");
        assert!(h.take().is_empty(), "the position covers seq 30");
        h.logged(31, "/chat/a");
        assert_eq!(h.take().len(), 1);
    }

    #[test]
    fn an_ack_for_another_subscription_or_pattern_is_ignored() {
        let h = Harness::new();
        h.subscribe(1, "/chat/**", Some(10));
        h.subscribe(2, "/other/**", None);
        h.ack(1, "/lights/**", 50);
        h.ack(2, "/other/**", 50);
        h.ack(3, "/chat/**", 50);
        assert_eq!(h.cursor(1), Some(10));
        assert_eq!(h.cursor(2), None, "a plain subscription has no cursor");
    }

    #[test]
    fn a_plain_subscription_gets_each_logged_event_once() {
        let h = Harness::new();
        h.subscribe(1, "/**", None);
        h.subscribe(2, "/chat/**", Some(CURSOR_UNKNOWN));
        h.logged(10, "/chat/a");
        h.logged(11, "/chat/b");
        // A second resumable subscription replays from the start; the
        // plain one has already had these.
        h.subscribe(3, "/chat/**", Some(0));
        h.logged(10, "/chat/a");
        h.logged(11, "/chat/b");
        h.logged(12, "/chat/c");
        let seen = h.take();
        let for_sub = |id| {
            seen.iter()
                .filter(|(s, _)| *s == id)
                .map(|(_, a)| a.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(for_sub(1), vec!["/chat/a", "/chat/b", "/chat/c"]);
        assert_eq!(for_sub(2), vec!["/chat/a", "/chat/b", "/chat/c"]);
        assert_eq!(for_sub(3), vec!["/chat/a", "/chat/b", "/chat/c"]);
    }

    #[test]
    fn a_plain_publish_reaches_resumable_subscriptions_unchanged() {
        let h = Harness::new();
        h.subscribe(1, "/chat/**", Some(10));
        h.receive(Message::Publish(PublishMessage {
            address: "/chat/a".to_string(),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(Value::Null),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }));
        assert_eq!(h.take(), vec![(1, "/chat/a".to_string())]);
        assert_eq!(h.cursor(1), Some(10));
    }
}
