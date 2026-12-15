//! MQTT Server Adapter
//!
//! Allows MQTT clients to connect directly to the CLASP router. The adapter
//! translates MQTT protocol operations to CLASP operations:
//!
//! | MQTT | CLASP |
//! |------|-------|
//! | CONNECT | Hello → Session |
//! | SUBSCRIBE `sensors/#` | Subscribe `/mqtt/sensors/**` |
//! | PUBLISH `sensors/temp` | Set `/mqtt/sensors/temp` |
//! | QoS 0 | Fire-and-forget |
//! | QoS 1 | With ACK |
//! | Username/Password | Token auth |

use bytes::{Bytes, BytesMut};
use clasp_core::{codec, Message, SetMessage, SignalType, TokenInfo};
use dashmap::DashMap;
use mqttbytes::v4::{
    ConnAck, ConnectReturnCode, Packet, PingResp, PubAck, Publish, SubAck, SubscribeReasonCode,
};
use mqttbytes::QoS;
use parking_lot::RwLock;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

mod config;
mod conn;
pub use config::{MqttServerConfig, TlsConfig};
mod session;
use session::MqttSession;
mod payload;
mod rate;
#[cfg(feature = "mqtts")]
mod tls;
use conn::MqttStream;
mod sender;
mod topics;
use payload::{mqtt_payload_to_value, value_to_mqtt_payload};
use sender::MqttTransportSender;
use tokio::sync::mpsc;
use topics::{
    clasp_address_to_mqtt_topic, mqtt_topic_to_clasp_address, mqtt_topic_to_clasp_pattern,
    parent_topic, PARENT_TOPIC,
};
use tracing::{debug, error, info, warn};

use crate::bus_interest::BusInterest;
use crate::error::{Result, RouterError};
use crate::router::WriteValidator;
use crate::session::{Session, SessionId};
use crate::state::RouterState;
use crate::subscription::{Subscription, SubscriptionManager};

use clasp_core::security::{TokenValidator, ValidationResult};

/// MQTT Server Adapter
///
/// Accepts MQTT client connections and translates them to CLASP operations.
pub struct MqttServerAdapter {
    config: MqttServerConfig,
    /// Reference to router sessions
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    /// Reference to router subscriptions
    subscriptions: Arc<SubscriptionManager>,
    /// Reference to router state
    state: Arc<RouterState>,
    /// MQTT sessions by client_id
    mqtt_sessions: Arc<DashMap<String, Arc<MqttSession>>>,
    /// Running flag
    running: Arc<RwLock<bool>>,
    /// Token validator for authentication (if require_auth is true)
    validator: Option<Arc<dyn TokenValidator>>,
    /// The router's write validator (app-config rules) and signal
    /// transforms, applied to every PUBLISH like a CLASP SET
    writes: crate::write_path::WriteHooks,
    /// The router's cross-pod bus. With it, MQTT subscriptions register bus
    /// interest and MQTT PUBLISHes reach other pods, as CLASP ones do.
    bus: Option<Arc<BusInterest>>,
    /// Delivery to CLASP sessions, with the router's visibility policy
    /// once the router starts the adapter.
    deliverer: crate::delivery::Deliverer,
    /// How long a new connection has to finish TLS and send CONNECT.
    connect_timeout: Duration,
}

/// How long a new connection has to finish TLS and send CONNECT.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

impl MqttServerAdapter {
    /// Create a new MQTT server adapter
    pub fn new(
        config: MqttServerConfig,
        sessions: Arc<DashMap<SessionId, Arc<Session>>>,
        subscriptions: Arc<SubscriptionManager>,
        state: Arc<RouterState>,
    ) -> Self {
        let deliverer = crate::delivery::Deliverer::new(
            Arc::clone(&sessions),
            Arc::clone(&subscriptions),
            Arc::clone(&state),
            None,
        );
        Self {
            config,
            sessions,
            subscriptions,
            state,
            mqtt_sessions: Arc::new(DashMap::new()),
            running: Arc::new(RwLock::new(false)),
            validator: None,
            writes: Default::default(),
            bus: None,
            deliverer,
            connect_timeout: CONNECT_TIMEOUT,
        }
    }

    #[cfg(test)]
    fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Join the router's cross-pod bus (the router does this when it starts
    /// the adapter).
    pub(crate) fn with_bus(mut self, bus: Arc<BusInterest>) -> Self {
        self.bus = Some(bus);
        self
    }

    /// Deliver through the router's delivery path, so MQTT clients and the
    /// CLASP clients MQTT writes reach are held to its visibility policy
    /// (the router does this when it starts the adapter).
    pub(crate) fn with_deliverer(mut self, deliverer: crate::delivery::Deliverer) -> Self {
        self.deliverer = deliverer;
        self
    }

    /// Set a token validator for authentication
    ///
    /// When `require_auth` is true in the config, MQTT clients must provide
    /// username/password. The password is treated as the CLASP token and
    /// validated using this validator.
    pub fn with_validator(mut self, validator: Arc<dyn TokenValidator>) -> Self {
        self.validator = Some(validator);
        self
    }

    /// Apply the router's write validator to MQTT PUBLISH, as the router
    /// does to SET and PUBLISH from CLASP clients.
    pub fn with_write_validator(mut self, validator: Arc<dyn WriteValidator>) -> Self {
        self.writes.validator = Some(validator);
        self
    }

    /// Apply the router's signal transforms to MQTT PUBLISH, as the router
    /// does to a CLASP SET (the router does this when it starts the adapter).
    pub(crate) fn with_transforms(mut self, transforms: Arc<dyn crate::SignalTransform>) -> Self {
        self.writes.transforms = Some(transforms);
        self
    }

    /// Start the MQTT server
    pub async fn serve(&self) -> Result<()> {
        let acceptor: conn::Acceptor = match &self.config.tls {
            None => None,
            #[cfg(feature = "mqtts")]
            Some(tls) => Some(tls::acceptor(tls)?),
            #[cfg(not(feature = "mqtts"))]
            Some(_) => {
                return Err(RouterError::Config(
                    "MQTT TLS needs clasp-router built with the mqtts feature".into(),
                ))
            }
        };
        let listener = TcpListener::bind(&self.config.bind_addr)
            .await
            .map_err(|e| RouterError::Transport(e.into()))?;

        info!("MQTT server listening on {}", self.config.bind_addr);
        *self.running.write() = true;

        // Start session cleanup task
        self.start_cleanup_task();

        // One permit per open connection, from accept to close: a client
        // that has not sent CONNECT yet, or reuses a client id, counts too.
        let slots = (self.config.max_clients > 0)
            .then(|| Arc::new(tokio::sync::Semaphore::new(self.config.max_clients)));

        while *self.running.read() {
            match listener.accept().await {
                Ok((stream, peer_addr)) => {
                    let slot = match slots.as_ref().map(|s| Arc::clone(s).try_acquire_owned()) {
                        Some(Err(_)) => {
                            warn!(
                                "Rejecting MQTT connection from {}: max clients reached",
                                peer_addr
                            );
                            continue;
                        }
                        Some(Ok(slot)) => Some(slot),
                        None => None,
                    };

                    info!("MQTT connection from {}", peer_addr);
                    // Copy without the `mqtts` feature, a TLS acceptor with it.
                    #[allow(clippy::clone_on_copy)]
                    let acceptor = acceptor.clone();
                    self.spawn_connection_handler(stream, peer_addr, acceptor, slot);
                }
                Err(e) => {
                    error!("MQTT accept error: {}", e);
                }
            }
        }

        Ok(())
    }

    /// Start background cleanup task for timed-out sessions
    fn start_cleanup_task(&self) {
        let mqtt_sessions = Arc::clone(&self.mqtt_sessions);
        let clasp_sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let running = Arc::clone(&self.running);
        let timeout = Duration::from_secs(self.config.session_timeout_secs);
        let bus = self.bus.clone();

        tokio::spawn(async move {
            let check_interval = Duration::from_secs(30);

            loop {
                tokio::time::sleep(check_interval).await;

                if !*running.read() {
                    break;
                }

                // Find timed-out sessions
                let timed_out: Vec<String> = mqtt_sessions
                    .iter()
                    .filter(|entry| entry.value().idle_duration() > timeout)
                    .map(|entry| entry.key().clone())
                    .collect();

                for client_id in timed_out {
                    if let Some((_, mqtt_session)) = mqtt_sessions.remove(&client_id) {
                        info!(
                            "MQTT session {} timed out after {:?}",
                            client_id,
                            mqtt_session.idle_duration()
                        );
                        // Clean up CLASP session
                        clasp_sessions.remove(&mqtt_session.clasp_session_id);
                        subscriptions.remove_session(&mqtt_session.clasp_session_id);
                        if let Some(ref bus) = bus {
                            bus.remove_session(&mqtt_session.clasp_session_id).await;
                        }
                    }
                }
            }
        });
    }

    /// Spawn a connection handler for an MQTT client
    fn spawn_connection_handler(
        &self,
        stream: TcpStream,
        peer_addr: SocketAddr,
        acceptor: conn::Acceptor,
        slot: Option<tokio::sync::OwnedSemaphorePermit>,
    ) {
        let config = self.config.clone();
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let state = Arc::clone(&self.state);
        let mqtt_sessions = Arc::clone(&self.mqtt_sessions);
        let running = Arc::clone(&self.running);
        let validator = self.validator.clone();
        let writes = self.writes.clone();
        let bus = self.bus.clone();
        let deliverer = self.deliverer.clone();
        let connect_deadline = tokio::time::Instant::now() + self.connect_timeout;

        tokio::spawn(async move {
            let _slot = slot;
            let stream =
                match tokio::time::timeout_at(connect_deadline, conn::open(stream, acceptor)).await
                {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(e)) => {
                        debug!("MQTT connection {} failed TLS: {}", peer_addr, e);
                        return;
                    }
                    Err(_) => {
                        debug!("MQTT connection {} did not finish TLS in time", peer_addr);
                        return;
                    }
                };
            if let Err(e) = handle_mqtt_connection(
                stream,
                peer_addr,
                config,
                sessions,
                subscriptions,
                state,
                mqtt_sessions,
                running,
                validator,
                writes,
                bus,
                deliverer,
                connect_deadline,
            )
            .await
            {
                debug!("MQTT connection {} ended: {}", peer_addr, e);
            }
        });
    }

    /// Stop the MQTT server
    pub fn stop(&self) {
        *self.running.write() = false;
    }

    /// Get connected client count
    pub fn client_count(&self) -> usize {
        self.mqtt_sessions.len()
    }
}

/// Handle an individual MQTT connection
#[allow(clippy::too_many_arguments)]
async fn handle_mqtt_connection(
    mut stream: MqttStream,
    peer_addr: SocketAddr,
    config: MqttServerConfig,
    clasp_sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: Arc<SubscriptionManager>,
    state: Arc<RouterState>,
    mqtt_sessions: Arc<DashMap<String, Arc<MqttSession>>>,
    running: Arc<RwLock<bool>>,
    validator: Option<Arc<dyn TokenValidator>>,
    writes: crate::write_path::WriteHooks,
    bus: Option<Arc<BusInterest>>,
    deliverer: crate::delivery::Deliverer,
    connect_deadline: tokio::time::Instant,
) -> Result<()> {
    let mut read_buf = BytesMut::with_capacity(4096);

    // Create channel for sending data to this client
    let (tx, mut rx) = mpsc::channel::<Bytes>(100);

    // Wait for CONNECT packet
    let connect = loop {
        if !*running.read() {
            return Ok(());
        }

        // Read data, until the CONNECT deadline
        let n = tokio::time::timeout_at(connect_deadline, stream.read_buf(&mut read_buf))
            .await
            .map_err(|_| RouterError::Protocol("no CONNECT in time".into()))??;
        if n == 0 {
            return Err(RouterError::Protocol("Connection closed".into()));
        }

        // Try to parse CONNECT packet
        match mqttbytes::v4::read(&mut read_buf, 65535) {
            Ok(Packet::Connect(connect)) => break connect,
            Ok(other) => {
                warn!("Expected CONNECT, got {:?}", other);
                return Err(RouterError::Protocol("Expected CONNECT packet".into()));
            }
            Err(mqttbytes::Error::InsufficientBytes(_)) => {
                // Need more data
                continue;
            }
            Err(e) => {
                return Err(RouterError::Protocol(format!("MQTT parse error: {}", e)));
            }
        }
    };

    let client_id = connect.client_id.clone();
    info!("MQTT CONNECT from {} (client_id: {})", peer_addr, client_id);

    // Validate credentials if required. A valid token's scopes and expiry
    // are kept on the session, so MQTT traffic is held to the same scopes as
    // a CLASP client presenting that token.
    let mut auth: Option<(String, TokenInfo)> = None;
    if config.require_auth {
        let login = match &connect.login {
            Some(login) => login,
            None => {
                let connack = ConnAck {
                    session_present: false,
                    code: ConnectReturnCode::BadUserNamePassword,
                };
                let mut buf = BytesMut::new();
                connack.write(&mut buf)?;
                stream.write_all(&buf).await?;
                return Err(RouterError::Auth("Authentication required".into()));
            }
        };

        // Validate password as CLASP token
        let token = &login.password;
        if let Some(ref validator) = validator {
            match validator.validate(token) {
                ValidationResult::Valid(token_info) => {
                    debug!("MQTT client {} authenticated successfully", client_id);
                    auth = Some((token.clone(), token_info));
                }
                ValidationResult::Invalid(reason) => {
                    warn!("MQTT auth failed for {}: {}", client_id, reason);
                    let connack = ConnAck {
                        session_present: false,
                        code: ConnectReturnCode::BadUserNamePassword,
                    };
                    let mut buf = BytesMut::new();
                    connack.write(&mut buf)?;
                    stream.write_all(&buf).await?;
                    return Err(RouterError::Auth(format!("Invalid token: {}", reason)));
                }
                ValidationResult::NotMyToken => {
                    warn!(
                        "MQTT auth failed for {}: unrecognized token format",
                        client_id
                    );
                    let connack = ConnAck {
                        session_present: false,
                        code: ConnectReturnCode::BadUserNamePassword,
                    };
                    let mut buf = BytesMut::new();
                    connack.write(&mut buf)?;
                    stream.write_all(&buf).await?;
                    return Err(RouterError::Auth("Unrecognized token format".into()));
                }
                ValidationResult::Expired => {
                    warn!("MQTT auth failed for {}: token expired", client_id);
                    let connack = ConnAck {
                        session_present: false,
                        code: ConnectReturnCode::NotAuthorized,
                    };
                    let mut buf = BytesMut::new();
                    connack.write(&mut buf)?;
                    stream.write_all(&buf).await?;
                    return Err(RouterError::Auth("Token expired".into()));
                }
            }
        } else {
            warn!("MQTT require_auth enabled but no validator configured - rejecting connection");
            let connack = ConnAck {
                session_present: false,
                code: ConnectReturnCode::ServiceUnavailable,
            };
            let mut buf = BytesMut::new();
            connack.write(&mut buf)?;
            stream.write_all(&buf).await?;
            return Err(RouterError::Auth("No token validator configured".into()));
        }
    }

    // Create CLASP session (using a transport sender that writes to our channel)
    let mqtt_sender = MqttTransportSender::new(tx.clone());
    let mut clasp_session = Session::new(
        Arc::new(mqtt_sender),
        format!("mqtt:{}", client_id),
        vec!["mqtt".to_string()],
    );
    if let Some((token, info)) = auth {
        clasp_session.set_authenticated(token, info.subject, info.scopes);
        clasp_session.set_token_expiry(info.expires_at);
    }
    let clasp_session = Arc::new(clasp_session);
    deliverer.attach(&clasp_session);
    let session = Arc::clone(&clasp_session);
    let clasp_session_id = clasp_session.id.clone();
    clasp_sessions.insert(clasp_session_id.clone(), clasp_session);

    // Create MQTT session
    let mqtt_session = Arc::new(MqttSession::new(
        clasp_session_id.clone(),
        client_id.clone(),
        peer_addr,
        tx,
    ));
    // Keyed by the CLASP session, which is this connection's own: two
    // connections with one client id do not replace each other.
    mqtt_sessions.insert(clasp_session_id.clone(), Arc::clone(&mqtt_session));

    // Send CONNACK
    let connack = ConnAck {
        session_present: false,
        code: ConnectReturnCode::Success,
    };
    let mut buf = BytesMut::new();
    connack.write(&mut buf)?;
    stream.write_all(&buf).await?;

    info!(
        "MQTT session established: {} -> {}",
        client_id, clasp_session_id
    );

    // The session ends when its token expires, or when the router evicts it
    // (the token recheck found the token revoked).
    let token_expiry = crate::session::sleep_until_token_expiry(session.token_expires_at());
    tokio::pin!(token_expiry);

    // Main loop: handle incoming packets and outgoing messages
    loop {
        if !*running.read() {
            break;
        }

        tokio::select! {
            _ = &mut token_expiry => {
                info!("MQTT client {}: token expired, disconnecting", client_id);
                break;
            }
            _ = session.evicted() => {
                info!("MQTT client {}: session closed by the router", client_id);
                break;
            }

            // Read from MQTT client
            result = stream.read_buf(&mut read_buf) => {
                match result {
                    Ok(0) => {
                        info!("MQTT client {} disconnected", client_id);
                        break;
                    }
                    Ok(_) => {
                        mqtt_session.touch();
                        // Any packet, PINGREQ included, is activity for the
                        // router's idle sweep too, which cannot probe an MQTT
                        // client with a CLASP PING.
                        session.touch();

                        // Process all complete packets in buffer. A
                        // DISCONNECT or a malformed packet ends the
                        // connection.
                        let mut close = false;
                        loop {
                            match mqttbytes::v4::read(&mut read_buf, 65535) {
                                Ok(packet) => {
                                    if let Err(e) = handle_mqtt_packet(
                                        &packet,
                                        &mqtt_session,
                                        &config,
                                        &subscriptions,
                                        &state,
                                        &clasp_sessions,
                                        &writes,
                                        bus.as_deref(),
                                        &deliverer,
                                        &mut stream,
                                    ).await {
                                        warn!("Error handling MQTT packet: {}", e);
                                    }

                                    // Check for DISCONNECT
                                    if matches!(packet, Packet::Disconnect) {
                                        info!("MQTT client {} sent DISCONNECT", client_id);
                                        close = true;
                                        break;
                                    }
                                }
                                Err(mqttbytes::Error::InsufficientBytes(_)) => {
                                    // Need more data
                                    break;
                                }
                                Err(e) => {
                                    warn!("MQTT parse error from {}, closing: {}", client_id, e);
                                    close = true;
                                    break;
                                }
                            }
                        }
                        if close {
                            break;
                        }
                    }
                    Err(e) => {
                        error!("MQTT read error: {}", e);
                        break;
                    }
                }
            }

            // Send outgoing messages to MQTT client
            Some(data) = rx.recv() => {
                if let Err(e) = stream.write_all(&data).await {
                    error!("MQTT write error: {}", e);
                    break;
                }
            }
        }
    }

    // Cleanup
    mqtt_sessions.remove(&clasp_session_id);
    clasp_sessions.remove(&clasp_session_id);
    subscriptions.remove_session(&clasp_session_id);
    if let Some(ref bus) = bus {
        bus.remove_session(&clasp_session_id).await;
    }

    info!("MQTT session {} cleaned up", client_id);
    Ok(())
}

/// Handle a single MQTT packet
/// Hold the extra subscription `parent_id` for the parent topic of a filter
/// ending in `/#`, or drop the one an earlier SUBSCRIBE of the filter held
/// when `parent` is `None`. Returns the parent's pattern when it is held,
/// and `Err` when it is wanted but cannot be held (the pod is at its bus
/// subject limit), having dropped any earlier one.
async fn hold_parent_topic(
    parent: Option<String>,
    session_id: &SessionId,
    parent_id: u32,
    subscriptions: &SubscriptionManager,
    bus: Option<&BusInterest>,
) -> std::result::Result<Option<String>, ()> {
    let wanted = parent.is_some();
    if let Some(parent) = parent {
        if let Ok(subscription) = Subscription::new(
            parent_id,
            session_id.clone(),
            &parent,
            vec![],
            Default::default(),
        ) {
            let interest = match bus {
                Some(bus) => bus.add(session_id, parent_id, &parent).await,
                None => true,
            };
            if interest {
                subscriptions.add(subscription);
                return Ok(Some(parent));
            }
        }
    }
    subscriptions.remove(session_id, parent_id);
    if let Some(bus) = bus {
        bus.remove(session_id, parent_id).await;
    }
    if wanted {
        Err(())
    } else {
        Ok(None)
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_mqtt_packet(
    packet: &Packet,
    mqtt_session: &Arc<MqttSession>,
    config: &MqttServerConfig,
    subscriptions: &Arc<SubscriptionManager>,
    state: &Arc<RouterState>,
    clasp_sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    writes: &crate::write_path::WriteHooks,
    bus: Option<&BusInterest>,
    deliverer: &crate::delivery::Deliverer,
    stream: &mut MqttStream,
) -> Result<()> {
    // The scopes live on the CLASP session. One the router has already
    // removed (evicted, its token revoked) is allowed nothing.
    let session = clasp_sessions
        .get(&mqtt_session.clasp_session_id)
        .map(|entry| Arc::clone(entry.value()));
    let may_read = |pattern: &str| {
        session
            .as_ref()
            .is_some_and(|s| s.may_read_pattern(pattern))
    };
    let may_write = |address: &str| {
        session
            .as_ref()
            .is_some_and(|s| s.has_write_scope(address, SignalType::Param))
    };
    if rate::refused(packet, session.as_deref(), &mqtt_session.client_id, stream).await? {
        return Ok(());
    }
    match packet {
        Packet::Subscribe(subscribe) => {
            debug!(
                "MQTT SUBSCRIBE from {}: {:?}",
                mqtt_session.client_id, subscribe.filters
            );

            let mut return_codes = Vec::new();

            for filter in &subscribe.filters {
                let topic_filter = &filter.path;
                let qos = filter.qos;

                // Convert MQTT topic filter to CLASP pattern
                let clasp_pattern = mqtt_topic_to_clasp_pattern(&config.namespace, topic_filter);

                // The address limits a CLASP SUBSCRIBE is held to at decode.
                if let Err(e) = clasp_core::limits::check_address(&clasp_pattern) {
                    warn!(
                        "MQTT client {} refused SUBSCRIBE: {}",
                        mqtt_session.client_id, e
                    );
                    return_codes.push(SubscribeReasonCode::Failure);
                    continue;
                }

                // Same rule as a CLASP SUBSCRIBE: an explicit read scope.
                if !may_read(&clasp_pattern) {
                    warn!(
                        "MQTT client {} denied SUBSCRIBE to {}: insufficient scope",
                        mqtt_session.client_id, clasp_pattern
                    );
                    return_codes.push(SubscribeReasonCode::Failure);
                    continue;
                }

                // A SUBSCRIBE for a filter the client already holds replaces
                // that subscription (MQTT 3.1.1, 3.8.4), so it keeps its id.
                let existing = mqtt_session
                    .mqtt_subscriptions
                    .lock()
                    .get(topic_filter.as_str())
                    .copied();
                // The router's per-session limit; replacing a held filter
                // does not count.
                let max = deliverer.max_subscriptions();
                if existing.is_none()
                    && max > 0
                    && mqtt_session.mqtt_subscriptions.lock().len() >= max
                {
                    warn!(
                        "MQTT client {} refused SUBSCRIBE to {}: subscription limit {} reached",
                        mqtt_session.client_id, topic_filter, max
                    );
                    return_codes.push(SubscribeReasonCode::Failure);
                    continue;
                }
                let sub_id = existing.unwrap_or_else(|| mqtt_session.next_subscription_id());
                match Subscription::new(
                    sub_id,
                    mqtt_session.clasp_session_id.clone(),
                    &clasp_pattern,
                    vec![], // All signal types
                    Default::default(),
                ) {
                    Ok(subscription) => {
                        // Cross-pod interest first, as for a CLASP SUBSCRIBE,
                        // so a pod at its bus subject limit refuses before
                        // anything changes.
                        if let Some(bus) = bus {
                            if !bus
                                .add(&mqtt_session.clasp_session_id, sub_id, &clasp_pattern)
                                .await
                            {
                                return_codes.push(SubscribeReasonCode::Failure);
                                continue;
                            }
                        }
                        subscriptions.add(subscription);

                        // The parent topic of `a/#`, when the token may read
                        // it. The router delivers each write once per
                        // session, so the two subscriptions never repeat one.
                        let parent = parent_topic(topic_filter)
                            .map(|parent| mqtt_topic_to_clasp_pattern(&config.namespace, parent))
                            .filter(|parent| may_read(parent));
                        let session_id = &mqtt_session.clasp_session_id;
                        let parent = match hold_parent_topic(
                            parent,
                            session_id,
                            sub_id | PARENT_TOPIC,
                            subscriptions,
                            bus,
                        )
                        .await
                        {
                            Ok(parent) => parent,
                            Err(()) => {
                                // Without its parent topic the filter would
                                // be served in part: refuse all of it, as at
                                // the subject limit.
                                subscriptions.remove(session_id, sub_id);
                                if let Some(bus) = bus {
                                    bus.remove(session_id, sub_id).await;
                                }
                                mqtt_session
                                    .mqtt_subscriptions
                                    .lock()
                                    .remove(topic_filter.as_str());
                                return_codes.push(SubscribeReasonCode::Failure);
                                continue;
                            }
                        };
                        mqtt_session
                            .mqtt_subscriptions
                            .lock()
                            .insert(topic_filter.clone(), sub_id);
                        return_codes.push(SubscribeReasonCode::Success(qos));
                        debug!(
                            "MQTT subscription {} -> CLASP pattern {}",
                            topic_filter, clasp_pattern
                        );

                        // Send current state matching this pattern as
                        // retained messages: what the client may read and
                        // the visibility policy shows it.
                        let mut snapshot = state.snapshot(&clasp_pattern);
                        if let Some(parent) = &parent {
                            snapshot.params.extend(state.snapshot(parent).params);
                        }
                        let retained = match session.as_deref() {
                            Some(session) => deliverer.retained_for(session, snapshot.params),
                            None => Vec::new(),
                        };
                        for param in retained {
                            let mqtt_topic =
                                clasp_address_to_mqtt_topic(&config.namespace, &param.address);
                            let payload = value_to_mqtt_payload(&param.value);

                            let publish = Publish::new(&mqtt_topic, QoS::AtMostOnce, payload);
                            let mut buf = BytesMut::new();
                            publish.write(&mut buf)?;
                            stream.write_all(&buf).await?;
                        }
                    }
                    Err(e) => {
                        warn!("Invalid MQTT subscription pattern: {}", e);
                        return_codes.push(SubscribeReasonCode::Failure);
                    }
                }
            }

            // Send SUBACK
            let suback = SubAck {
                pkid: subscribe.pkid,
                return_codes,
            };
            let mut buf = BytesMut::new();
            suback.write(&mut buf)?;
            stream.write_all(&buf).await?;
        }

        Packet::Publish(publish) => {
            debug!(
                "MQTT PUBLISH from {}: {} ({} bytes)",
                mqtt_session.client_id,
                publish.topic,
                publish.payload.len()
            );

            // Convert MQTT topic to CLASP address
            let clasp_address = mqtt_topic_to_clasp_address(&config.namespace, &publish.topic);

            // Parse payload to CLASP value
            let value = mqtt_payload_to_value(&publish.payload);

            // Same rules as a CLASP SET: the scope, then the router's write
            // validator. MQTT 3.1.1 has no way to refuse a PUBLISH, so it is
            // dropped (and still acknowledged at QoS 1, so the client does
            // not resend it forever).
            let refusal = if let Err(e) = clasp_core::limits::check_address(&clasp_address) {
                Some(e.to_string())
            } else if !may_write(&clasp_address) {
                Some("insufficient scope".to_string())
            } else {
                session.as_deref().and_then(|session| {
                    writes
                        .validate(&clasp_address, &value, session, state)
                        .err()
                })
            };
            if let Some(reason) = refusal {
                warn!(
                    "MQTT client {} denied PUBLISH to {}: {}",
                    mqtt_session.client_id, clasp_address, reason
                );
                if publish.qos == QoS::AtLeastOnce {
                    let puback = PubAck { pkid: publish.pkid };
                    let mut buf = BytesMut::new();
                    puback.write(&mut buf)?;
                    stream.write_all(&buf).await?;
                }
                return Ok(());
            }

            // Apply to state, after the signal transforms
            let set_msg = SetMessage {
                address: clasp_address.clone(),
                value: value.clone(),
                revision: None,
                lock: false,
                unlock: false,
                ttl: None,
            };
            let set_msg = writes.transformed(&set_msg).into_owned();

            if let Ok(revision) = state.apply_set(&set_msg, &mqtt_session.clasp_session_id) {
                // Broadcast to CLASP subscribers
                let subscribers =
                    subscriptions.find_subscribers(&clasp_address, Some(SignalType::Param));

                let mut updated_set = set_msg.clone();
                updated_set.revision = Some(revision);
                let broadcast_msg = Message::Set(updated_set);

                if let Ok(bytes) = codec::encode(&broadcast_msg) {
                    // Not back to the MQTT sender.
                    deliverer.fanout(
                        &broadcast_msg,
                        &bytes,
                        &subscribers,
                        Some(&mqtt_session.clasp_session_id),
                    );
                    // To other pods, with its revision, as a CLASP SET.
                    if let Some(bus) = bus.filter(|bus| bus.is_active()) {
                        bus.publish(&clasp_address, bytes).await;
                    }
                }

                // Send PUBACK for QoS 1
                if publish.qos == QoS::AtLeastOnce {
                    let puback = PubAck { pkid: publish.pkid };
                    let mut buf = BytesMut::new();
                    puback.write(&mut buf)?;
                    stream.write_all(&buf).await?;
                }
            }
        }

        Packet::Unsubscribe(unsubscribe) => {
            debug!(
                "MQTT UNSUBSCRIBE from {}: {:?}",
                mqtt_session.client_id, unsubscribe.topics
            );

            for topic in &unsubscribe.topics {
                let removed = mqtt_session.mqtt_subscriptions.lock().remove(topic);
                if let Some(sub_id) = removed {
                    for id in [sub_id, sub_id | PARENT_TOPIC] {
                        subscriptions.remove(&mqtt_session.clasp_session_id, id);
                        if let Some(bus) = bus {
                            bus.remove(&mqtt_session.clasp_session_id, id).await;
                        }
                    }
                }
            }

            // Send UNSUBACK
            let unsuback = mqttbytes::v4::UnsubAck {
                pkid: unsubscribe.pkid,
            };
            let mut buf = BytesMut::new();
            unsuback.write(&mut buf)?;
            stream.write_all(&buf).await?;
        }

        Packet::PingReq => {
            debug!("MQTT PINGREQ from {}", mqtt_session.client_id);
            let pingresp = PingResp;
            let mut buf = BytesMut::new();
            pingresp.write(&mut buf)?;
            stream.write_all(&buf).await?;
        }

        Packet::Disconnect => {
            info!("MQTT DISCONNECT from {}", mqtt_session.client_id);
            // Handled in main loop
        }

        other => {
            debug!("Unhandled MQTT packet: {:?}", other);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests;
