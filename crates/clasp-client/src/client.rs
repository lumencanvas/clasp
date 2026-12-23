//! Main Clasp client implementation

use bytes::Bytes;
use clasp_core::error::ErrorCode;
use clasp_core::{
    codec, time::ClockSync, BundleMessage, ErrorMessage, GesturePhase, HelloMessage, Message,
    PublishMessage, SetMessage, SignalDefinition, SignalType, SubscribeMessage, TimelineData,
    UnsubscribeMessage, Value, PROTOCOL_VERSION,
};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use dashmap::DashMap;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};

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

mod fresh;
mod gets;
use gets::PendingGets;
#[cfg(feature = "p2p")]
mod p2p_methods;
mod reconnect;
mod send_task;
use send_task::answer_ping;
mod subscribe;
mod welcome;
pub use subscribe::SubscribeLimits;
pub use welcome::ServerInfo;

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
    /// What it asked the router to thin, sent again on resubscribe.
    limits: subscribe::SubscribeLimits,
}

impl ClientSubscription {
    fn resume_option(&self) -> Option<u64> {
        self.cursor.as_ref().map(|c| c.load(Ordering::SeqCst))
    }

    /// Advance the cursor to `seq` if it is new. Returns whether it was.
    fn advance(cursor: &AtomicU64, seq: u64) -> bool {
        // A compare-exchange loop: `fetch_update` is deprecated on newer
        // Rust and its replacement is newer than the MSRV.
        let mut current = cursor.load(Ordering::SeqCst);
        loop {
            if !(current == CURSOR_UNKNOWN || seq > current) {
                return false;
            }
            match cursor.compare_exchange_weak(current, seq, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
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

    /// Treat every cached value as new again, so the first snapshot that
    /// holds it gives it to every matching subscription once more. Called
    /// for each WELCOME: values held before a reconnect go to the callbacks
    /// again, as in 4.5, since an app may have cleared what it showed when
    /// the connection dropped.
    fn forget_arrivals(&self) {
        self.param_arrivals.clear();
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

    /// The router's WELCOME, from the last connection
    server: RwLock<Option<ServerInfo>>,

    /// Connection state
    connected: Arc<RwLock<bool>>,

    /// Sender for outgoing messages
    sender: RwLock<Option<mpsc::Sender<Bytes>>>,

    /// The connection's transport, so `close` can close it once the send
    /// task has written what is queued (see `send_task`).
    transport: RwLock<Option<Arc<dyn TransportSender>>>,

    /// The task writing `sender`'s queue to `transport`.
    send_task: parking_lot::Mutex<Option<tokio::task::JoinHandle<()>>>,

    /// Local param cache
    params: Arc<DashMap<String, Value>>,

    /// Subscriptions
    subscriptions: Arc<Subscriptions>,

    /// Ids for subscriptions and GETs, from one counter so that an ERROR's
    /// correlation id names one request.
    next_id: AtomicU32,

    /// Clock synchronization
    clock: RwLock<ClockSync>,

    /// GETs waiting for their reply
    pending_gets: Arc<PendingGets>,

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
            server: RwLock::new(None),
            connected: Arc::new(RwLock::new(false)),
            sender: RwLock::new(None),
            transport: RwLock::new(None),
            send_task: parking_lot::Mutex::new(None),
            params: Arc::new(DashMap::new()),
            subscriptions: Arc::new(Subscriptions::default()),
            next_id: AtomicU32::new(1),
            clock: RwLock::new(ClockSync::new()),
            pending_gets: Arc::new(PendingGets::default()),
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
        let (tx, rx) = mpsc::channel::<Bytes>(100);
        *self.sender.write() = Some(tx);

        // Spawn sender task
        let sender = Arc::new(sender);
        *self.transport.write() = Some(sender.clone());
        *self.send_task.lock() = Some(send_task::spawn(sender, rx));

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
                            self.welcomed(&welcome);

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
                                    // Weak, so it does not keep the queue open past `close`.
                                    let sender = self.sender.read().as_ref().map(|s| s.downgrade());
                                    if let Some(sender_tx) = sender {
                                        tokio::spawn(async move {
                                            while let Some(msg) = signal_rx.recv().await {
                                                let Some(sender_tx) = sender_tx.upgrade() else {
                                                    break;
                                                };
                                                if let Ok(encoded) = codec::encode(&msg) {
                                                    if let Err(e) = sender_tx.send(encoded).await {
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
                            if let Some(refused) = self.refusal(&msg) {
                                return Err(refused);
                            }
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
        // Weak, so it does not keep the queue open past `close`.
        let outbound = self.sender.read().as_ref().map(|s| s.downgrade());

        tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                match event {
                    TransportEvent::Data(data) => {
                        if let Ok((msg, _)) = codec::decode(&data) {
                            answer_ping(&msg, outbound.as_ref().and_then(|w| w.upgrade()).as_ref());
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

    /// A new id for a subscription or a GET.
    fn next_request_id(&self) -> u32 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    async fn add_subscription(
        &self,
        pattern: &str,
        cursor: Option<AtomicU64>,
        limits: SubscribeLimits,
        callback: SubscriptionCallback,
    ) -> Result<u32> {
        let id = self.next_request_id();
        let resume = cursor.as_ref().map(|c| c.load(Ordering::SeqCst));
        self.subscriptions.insert(
            id,
            ClientSubscription {
                pattern: pattern.to_string(),
                callback,
                cursor,
                since: AtomicU64::new(u64::MAX),
                limits,
            },
        );

        let msg = Message::Subscribe(SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: Some(limits.options(resume)),
        });

        self.send_message(&msg).await?;

        debug!("Subscribed to {} (id: {})", pattern, id);
        Ok(id)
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

    /// The last value received for `address`; current only while a subscription matches it
    pub fn cached(&self, address: &str) -> Option<Value> {
        self.params.get(address).map(|v| v.clone())
    }

    /// Close connection.
    /// Disables auto-reconnect and closes the connection.
    pub async fn close(&self) {
        self.intentionally_closed.store(true, Ordering::SeqCst);
        *self.connected.write() = false;
        // Closes the queue: the send task writes what it holds, then ends.
        *self.sender.write() = None;
        let task = self.send_task.lock().take();
        send_task::flush(task).await;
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
    pending_gets: &PendingGets,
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
            pending_gets.snapshot(snapshot);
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
        // not a failure, so it ends only that GET and is not logged.
        Message::Error(error) if error.code == ErrorCode::AddressNotFound as u16 => {
            pending_gets.error(error);
        }

        Message::Error(error) => {
            // A refused GET fails at once, on a router that echoes GET ids.
            pending_gets.error(error);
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
mod tests;
