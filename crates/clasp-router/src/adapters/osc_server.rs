//! OSC Server Adapter
//!
//! Accepts OSC (Open Sound Control) messages via UDP and translates them to CLASP operations.
//! Unlike traditional OSC which is connectionless, this adapter tracks UDP sources as sessions
//! enabling bidirectional communication.
//!
//! ## Session Tracking
//!
//! Each unique UDP source address (IP:port) is tracked as a session. Sessions are cleaned up
//! after a configurable timeout of inactivity.
//!
//! ## Address Mapping
//!
//! OSC addresses are prefixed with the configured namespace (default: `/osc`):
//! - OSC `/synth/volume` → CLASP `/osc/synth/volume`
//!
//! ## Bidirectional Communication
//!
//! When CLASP messages are published to addresses matching OSC subscriptions,
//! they are converted back to OSC and sent to the subscribed UDP clients.

use bytes::Bytes;
use clasp_core::{codec, Message, SetMessage, Value};
use dashmap::DashMap;
use parking_lot::RwLock;
use rosc::{OscBundle, OscMessage, OscPacket, OscType};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tracing::{debug, error, info, warn};

use crate::bus_interest::BusInterest;
use crate::error::{Result, RouterError};
use crate::session::{Session, SessionId};
use crate::state::RouterState;
use crate::subscription::{Subscription, SubscriptionManager};

/// OSC Server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OscServerConfig {
    /// Bind address for UDP socket (e.g., "0.0.0.0:8000")
    pub bind_addr: String,
    /// CLASP namespace prefix for OSC addresses (default: "/osc")
    #[serde(default = "default_namespace")]
    pub namespace: String,
    /// Session timeout in seconds (default: 30)
    #[serde(default = "default_session_timeout")]
    pub session_timeout_secs: u64,
    /// Auto-subscribe new sessions to all OSC addresses
    #[serde(default)]
    pub auto_subscribe: bool,
    /// Most sessions at once; each UDP source address is one. Packets from
    /// a new source past it are dropped. 0 = unlimited.
    #[serde(default = "default_max_sessions")]
    pub max_sessions: usize,
    /// Most sessions from one IP address (its ports). 0 = unlimited.
    #[serde(default = "default_max_sessions_per_ip")]
    pub max_sessions_per_ip: usize,
}

fn default_max_sessions() -> usize {
    1024
}

fn default_max_sessions_per_ip() -> usize {
    16
}

fn default_namespace() -> String {
    "/osc".to_string()
}

fn default_session_timeout() -> u64 {
    30
}

impl Default for OscServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:8000".to_string(),
            namespace: "/osc".to_string(),
            session_timeout_secs: 30,
            auto_subscribe: false,
            max_sessions: default_max_sessions(),
            max_sessions_per_ip: default_max_sessions_per_ip(),
        }
    }
}

/// Internal OSC session tracking
struct OscSession {
    /// CLASP session ID
    clasp_session_id: SessionId,
    /// UDP source address
    peer_addr: SocketAddr,
    /// Last activity timestamp
    last_seen: RwLock<Instant>,
    /// Active subscriptions (CLASP patterns)
    subscriptions: RwLock<HashSet<String>>,
    /// Next subscription ID
    next_sub_id: AtomicU32,
}

impl OscSession {
    fn new(clasp_session_id: SessionId, peer_addr: SocketAddr) -> Self {
        Self {
            clasp_session_id,
            peer_addr,
            last_seen: RwLock::new(Instant::now()),
            subscriptions: RwLock::new(HashSet::new()),
            next_sub_id: AtomicU32::new(1),
        }
    }

    fn touch(&self) {
        *self.last_seen.write() = Instant::now();
    }

    fn idle_duration(&self) -> Duration {
        self.last_seen.read().elapsed()
    }

    fn next_subscription_id(&self) -> u32 {
        self.next_sub_id.fetch_add(1, Ordering::Relaxed)
    }
}

/// OSC Server Adapter
///
/// Accepts OSC messages via UDP and translates them to CLASP operations.
/// Tracks UDP sources as sessions for bidirectional communication.
pub struct OscServerAdapter {
    config: OscServerConfig,
    /// Reference to router sessions
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    /// Reference to router subscriptions
    subscriptions: Arc<SubscriptionManager>,
    /// Reference to router state
    state: Arc<RouterState>,
    /// OSC sessions by peer address
    osc_sessions: Arc<DashMap<SocketAddr, Arc<OscSession>>>,
    /// Running flag, which follows the router's stop once it serves this
    running: super::Running,
    /// UDP socket for sending replies
    socket: Arc<RwLock<Option<Arc<UdpSocket>>>>,
    /// The router's cross-pod bus. With it, OSC auto-subscriptions register
    /// bus interest and OSC messages reach other pods, as CLASP SETs do.
    bus: Option<Arc<BusInterest>>,
    /// Delivery to CLASP sessions, with the router's visibility policy
    /// once the router starts the adapter.
    deliverer: crate::delivery::Deliverer,
    /// The router's write rules and signal transforms, applied to every
    /// OSC message like a CLASP SET.
    writes: crate::write_path::WriteHooks,
}

impl OscServerAdapter {
    /// Create a new OSC server adapter over the router's own maps. Only
    /// the router builds one (see `Router::serve_all`): it sets the
    /// delivery path, with its snapshot filter, before serving.
    pub(crate) fn new(
        config: OscServerConfig,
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
        let namespace = super::namespace::prefix(&config.namespace);
        Self {
            config: OscServerConfig {
                namespace,
                ..config
            },
            sessions,
            subscriptions,
            state,
            osc_sessions: Arc::new(DashMap::new()),
            running: Default::default(),
            socket: Arc::new(RwLock::new(None)),
            bus: None,
            deliverer,
            writes: Default::default(),
        }
    }

    /// End with the router: its stop ends the OSC sessions.
    pub(crate) fn with_router_stop(mut self, stop: tokio::sync::watch::Receiver<bool>) -> Self {
        self.running.follow(stop);
        self
    }

    /// Join the router's cross-pod bus (the router does this when it starts
    /// the adapter).
    pub(crate) fn with_bus(mut self, bus: Arc<BusInterest>) -> Self {
        self.bus = Some(bus);
        self
    }

    /// Deliver through the router's delivery path, so OSC peers and the
    /// CLASP clients OSC writes reach are held to its visibility policy
    /// (the router does this when it starts the adapter).
    pub(crate) fn with_deliverer(mut self, deliverer: crate::delivery::Deliverer) -> Self {
        self.deliverer = deliverer;
        self
    }

    /// Apply the router's write validator (app-config write rules) to OSC
    /// messages, as the router does to a CLASP SET.
    pub fn with_write_validator(mut self, validator: Arc<dyn crate::WriteValidator>) -> Self {
        self.writes.validator = Some(validator);
        self
    }

    /// Apply the router's signal transforms to OSC messages (the router
    /// does this when it starts the adapter).
    pub(crate) fn with_transforms(mut self, transforms: Arc<dyn crate::SignalTransform>) -> Self {
        self.writes.transforms = Some(transforms);
        self
    }

    /// Start the OSC server
    pub async fn serve(&self) -> Result<()> {
        let socket = UdpSocket::bind(&self.config.bind_addr)
            .await
            .map_err(|e| RouterError::Transport(e.into()))?;

        let socket = Arc::new(socket);
        *self.socket.write() = Some(Arc::clone(&socket));

        info!("OSC server listening on {}", self.config.bind_addr);
        self.running.set(true);
        let mut stopping = self.running.clone();

        // Start session cleanup task
        self.start_cleanup_task();

        // Start outgoing message handler
        self.start_outgoing_handler(Arc::clone(&socket));

        let mut buf = vec![0u8; 65535];

        while self.running.is_running() {
            let received = tokio::select! {
                received = socket.recv_from(&mut buf) => received,
                _ = stopping.stopped() => break,
            };
            match received {
                Ok((len, peer_addr)) => {
                    let data = &buf[..len];

                    if !clasp_core::limits::osc_nesting_within(
                        data,
                        clasp_core::limits::MAX_OSC_BUNDLE_DEPTH,
                    ) {
                        debug!("OSC packet from {} nests bundles too deep", peer_addr);
                        continue;
                    }

                    // Get or create session for this peer
                    let Some(osc_session) = self.get_or_create_session(peer_addr).await else {
                        continue;
                    };
                    osc_session.touch();
                    // A packet is activity for the router's idle sweep too.
                    if let Some(session) = self.sessions.get(&osc_session.clasp_session_id) {
                        session.touch();
                    }

                    // Parse and handle OSC packet
                    match rosc::decoder::decode_udp(data) {
                        Ok((_, packet)) => {
                            self.handle_osc_packet(&osc_session, packet).await;
                        }
                        Err(e) => {
                            warn!("OSC decode error from {}: {}", peer_addr, e);
                        }
                    }
                }
                Err(e) => {
                    error!("OSC recv error: {}", e);
                }
            }
        }

        // Nothing routes to these peers now: leave no session behind for
        // a graceful shutdown to wait on.
        self.running.set(false);
        let peers: Vec<SocketAddr> = self.osc_sessions.iter().map(|e| *e.key()).collect();
        for peer in peers {
            if let Some((_, osc_session)) = self.osc_sessions.remove(&peer) {
                self.sessions.remove(&osc_session.clasp_session_id);
                self.subscriptions
                    .remove_session(&osc_session.clasp_session_id);
                if let Some(ref bus) = self.bus {
                    bus.remove_session(&osc_session.clasp_session_id).await;
                }
            }
        }
        Ok(())
    }

    /// Get or create an OSC session for a peer address; `None` when a new
    /// one would pass the session caps.
    async fn get_or_create_session(&self, peer_addr: SocketAddr) -> Option<Arc<OscSession>> {
        if let Some(session) = self.osc_sessions.get(&peer_addr) {
            // The router's idle sweep may have evicted the CLASP session. Then
            // this peer starts over with a new one rather than keep a session
            // the router no longer routes to.
            if self.sessions.contains_key(&session.clasp_session_id) {
                return Some(Arc::clone(session.value()));
            }
        }
        if let Some((_, stale)) = self.osc_sessions.remove(&peer_addr) {
            self.subscriptions.remove_session(&stale.clasp_session_id);
            if let Some(ref bus) = self.bus {
                bus.remove_session(&stale.clasp_session_id).await;
            }
        }
        if self.at_session_cap(peer_addr) {
            return None;
        }

        // Create new OSC session
        let osc_sender = OscTransportSender::new(
            peer_addr,
            Arc::clone(&self.socket),
            self.config.namespace.clone(),
        );
        let clasp_session = Arc::new(Session::new(
            Arc::new(osc_sender),
            format!("osc:{}", peer_addr),
            vec!["osc".to_string()],
        ));
        clasp_session.set_peer(crate::session::Peer {
            transport: "osc",
            addr: Some(peer_addr),
        });
        self.deliverer.attach(&clasp_session);
        let clasp_session_id = clasp_session.id.clone();
        self.sessions
            .insert(clasp_session_id.clone(), Arc::clone(&clasp_session));

        let osc_session = Arc::new(OscSession::new(clasp_session_id.clone(), peer_addr));

        // Auto-subscribe if configured
        if self.config.auto_subscribe {
            let pattern = format!("{}/**", self.config.namespace);
            let sub_id = osc_session.next_subscription_id();
            if let Ok(subscription) = Subscription::new(
                sub_id,
                clasp_session_id.clone(),
                &pattern,
                vec![],
                Default::default(),
            ) {
                // OSC cannot be told about a refusal, so a pod at its bus
                // subject limit still delivers this pod's own writes to the
                // peer, and only the cross-pod ones are missing.
                if let Some(ref bus) = self.bus {
                    if !bus.add(&clasp_session_id, sub_id, &pattern).await {
                        warn!(
                            "OSC peer {} gets no writes from other pods under {}: this pod \
                             is at its bus subject limit",
                            peer_addr, pattern
                        );
                    }
                }
                self.subscriptions.add(subscription);
                osc_session.subscriptions.write().insert(pattern);
            }
        }

        self.osc_sessions
            .insert(peer_addr, Arc::clone(&osc_session));
        debug!("New OSC session from {} -> {}", peer_addr, clasp_session_id);

        Some(osc_session)
    }

    /// Whether a session for a new source would pass the total cap or the
    /// cap for its IP.
    fn at_session_cap(&self, peer_addr: SocketAddr) -> bool {
        let (max, per_ip) = (self.config.max_sessions, self.config.max_sessions_per_ip);
        if max > 0 && self.osc_sessions.len() >= max {
            debug!("OSC packet from {} dropped: at {} sessions", peer_addr, max);
            return true;
        }
        if per_ip > 0 {
            let ip = peer_addr.ip();
            let from_ip = self
                .osc_sessions
                .iter()
                .filter(|entry| entry.key().ip() == ip)
                .count();
            if from_ip >= per_ip {
                debug!(
                    "OSC packet from {} dropped: {} sessions from its IP",
                    peer_addr, per_ip
                );
                return true;
            }
        }
        false
    }

    /// Handle an OSC packet
    async fn handle_osc_packet(&self, osc_session: &Arc<OscSession>, packet: OscPacket) {
        match packet {
            OscPacket::Message(msg) => {
                self.handle_osc_message(osc_session, msg).await;
            }
            OscPacket::Bundle(bundle) => {
                self.handle_osc_bundle(osc_session, bundle).await;
            }
        }
    }

    /// Handle an OSC message
    /// The router's per-session rate limit: each OSC message costs one, and
    /// one over the limit is dropped.
    fn over_rate_limit(&self, osc_session: &OscSession) -> bool {
        let Some(session) = self.sessions.get(&osc_session.clasp_session_id) else {
            return false;
        };
        match session.take_rate(1) {
            crate::RateAdmit::Allowed => false,
            crate::RateAdmit::Refused { first } => {
                if first {
                    warn!(
                        "OSC peer {} is over the rate limit; dropping its messages",
                        osc_session.peer_addr
                    );
                }
                true
            }
        }
    }

    async fn handle_osc_message(&self, osc_session: &Arc<OscSession>, msg: OscMessage) {
        debug!(
            "OSC message from {}: {} {:?}",
            osc_session.peer_addr, msg.addr, msg.args
        );

        // Convert OSC address to CLASP address
        let clasp_address = format!("{}{}", self.config.namespace, msg.addr);
        if let Err(e) = clasp_core::limits::check_address(&clasp_address) {
            debug!("OSC message from {} refused: {}", osc_session.peer_addr, e);
            return;
        }
        if let Some(session) = self.sessions.get(&osc_session.clasp_session_id) {
            session.outbox.received();
        }
        if self.over_rate_limit(osc_session) {
            return;
        }

        // Convert OSC args to CLASP value
        let value = osc_args_to_value(&msg.args);

        // The router's write rules, as for a CLASP SET.
        if self.writes.validator.is_some() {
            let session = self
                .sessions
                .get(&osc_session.clasp_session_id)
                .map(|entry| Arc::clone(entry.value()));
            let refused = match session {
                Some(session) => self
                    .writes
                    .validate(&clasp_address, &value, &session, &self.state)
                    .err(),
                None => Some("no session".to_string()),
            };
            if let Some(reason) = refused {
                debug!(
                    "OSC message from {} to {} refused: {}",
                    osc_session.peer_addr, clasp_address, reason
                );
                return;
            }
        }

        // Apply to state, after the signal transforms
        let set_msg = SetMessage {
            address: clasp_address.clone(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        };
        let set_msg = self.writes.transformed(&set_msg).into_owned();

        // Delivered to CLASP subscribers, not back to the OSC sender.
        let sender = &osc_session.clasp_session_id;
        let stored = crate::write_path::write_param(
            &set_msg,
            sender,
            Some(sender),
            self.bus.as_deref(),
            &self.deliverer,
        )
        .await;
        if let Ok((_, frame)) = stored {
            crate::write_path::after_param_write(
                &set_msg,
                frame,
                sender,
                self.bus.as_deref(),
                &self.deliverer,
            )
            .await;
        }
    }

    /// Handle an OSC bundle
    async fn handle_osc_bundle(&self, osc_session: &Arc<OscSession>, bundle: OscBundle) {
        for packet in bundle.content {
            Box::pin(self.handle_osc_packet(osc_session, packet)).await;
        }
    }

    /// Start background cleanup task for timed-out sessions
    fn start_cleanup_task(&self) {
        let osc_sessions = Arc::clone(&self.osc_sessions);
        let clasp_sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let running = self.running.clone();
        let timeout = Duration::from_secs(self.config.session_timeout_secs);
        let bus = self.bus.clone();

        tokio::spawn(async move {
            let check_interval = Duration::from_secs(10);

            loop {
                tokio::time::sleep(check_interval).await;

                if !running.is_running() {
                    break;
                }

                // Find timed-out sessions
                let timed_out: Vec<SocketAddr> = osc_sessions
                    .iter()
                    .filter(|entry| entry.value().idle_duration() > timeout)
                    .map(|entry| *entry.key())
                    .collect();

                for peer_addr in timed_out {
                    if let Some((_, osc_session)) = osc_sessions.remove(&peer_addr) {
                        info!(
                            "OSC session {} timed out after {:?}",
                            peer_addr,
                            osc_session.idle_duration()
                        );
                        // Clean up CLASP session
                        clasp_sessions.remove(&osc_session.clasp_session_id);
                        subscriptions.remove_session(&osc_session.clasp_session_id);
                        if let Some(ref bus) = bus {
                            bus.remove_session(&osc_session.clasp_session_id).await;
                        }
                    }
                }
            }
        });
    }

    /// Start outgoing message handler
    fn start_outgoing_handler(&self, _socket: Arc<UdpSocket>) {
        // This is handled through the OscTransportSender
        // which converts CLASP messages to OSC and sends them
    }

    /// Stop the OSC server
    pub fn stop(&self) {
        self.running.set(false);
    }

    /// Get connected session count
    pub fn session_count(&self) -> usize {
        self.osc_sessions.len()
    }
}

/// Convert OSC arguments to CLASP Value
fn osc_args_to_value(args: &[OscType]) -> Value {
    if args.is_empty() {
        return Value::Null;
    }

    if args.len() == 1 {
        return osc_type_to_value(&args[0]);
    }

    // Multiple args become an array
    Value::Array(args.iter().map(osc_type_to_value).collect())
}

/// Convert a single OSC type to CLASP Value
fn osc_type_to_value(osc: &OscType) -> Value {
    match osc {
        OscType::Int(i) => Value::Int(*i as i64),
        OscType::Float(f) => Value::Float(*f as f64),
        OscType::String(s) => Value::String(s.clone()),
        OscType::Blob(b) => Value::Bytes(b.clone()),
        OscType::Time(_) => Value::Null, // OSC time tags not directly mappable
        OscType::Long(l) => Value::Int(*l),
        OscType::Double(d) => Value::Float(*d),
        OscType::Char(c) => Value::String(c.to_string()),
        OscType::Color(c) => {
            // Convert RGBA color to array
            Value::Array(vec![
                Value::Int(c.red as i64),
                Value::Int(c.green as i64),
                Value::Int(c.blue as i64),
                Value::Int(c.alpha as i64),
            ])
        }
        OscType::Midi(m) => {
            // Convert MIDI to array [port, status, data1, data2]
            Value::Array(vec![
                Value::Int(m.port as i64),
                Value::Int(m.status as i64),
                Value::Int(m.data1 as i64),
                Value::Int(m.data2 as i64),
            ])
        }
        OscType::Bool(b) => Value::Bool(*b),
        OscType::Nil => Value::Null,
        OscType::Inf => Value::Float(f64::INFINITY),
        OscType::Array(arr) => Value::Array(arr.content.iter().map(osc_type_to_value).collect()),
    }
}

/// Convert CLASP Value to OSC arguments
fn value_to_osc_args(value: &Value) -> Vec<OscType> {
    match value {
        Value::Null => vec![OscType::Nil],
        Value::Bool(b) => vec![OscType::Bool(*b)],
        Value::Int(i) => {
            if *i >= i32::MIN as i64 && *i <= i32::MAX as i64 {
                vec![OscType::Int(*i as i32)]
            } else {
                vec![OscType::Long(*i)]
            }
        }
        Value::Float(f) => vec![OscType::Float(*f as f32)],
        Value::String(s) => vec![OscType::String(s.clone())],
        Value::Bytes(b) => vec![OscType::Blob(b.clone())],
        Value::Array(arr) => arr.iter().flat_map(value_to_osc_args).collect(),
        Value::Map(map) => {
            // Maps are serialized as JSON string
            if let Ok(json) = serde_json::to_string(map) {
                vec![OscType::String(json)]
            } else {
                vec![OscType::Nil]
            }
        }
    }
}

/// Transport sender implementation for OSC clients
struct OscTransportSender {
    peer_addr: SocketAddr,
    socket: Arc<RwLock<Option<Arc<UdpSocket>>>>,
    /// The adapter's namespace prefix, taken off outgoing addresses.
    namespace: String,
}

impl OscTransportSender {
    fn new(
        peer_addr: SocketAddr,
        socket: Arc<RwLock<Option<Arc<UdpSocket>>>>,
        namespace: String,
    ) -> Self {
        Self {
            peer_addr,
            socket,
            namespace,
        }
    }
}

#[async_trait::async_trait]
impl clasp_transport::TransportSender for OscTransportSender {
    async fn send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        let socket = self.socket.read().clone();
        let socket = socket.ok_or(clasp_transport::TransportError::NotConnected)?;

        // Decode CLASP message and convert to OSC
        if let Ok((msg, _)) = codec::decode(&data) {
            if let Some(osc_data) = clasp_to_osc(&msg, &self.namespace) {
                socket
                    .send_to(&osc_data, self.peer_addr)
                    .await
                    .map_err(clasp_transport::TransportError::Io)?;
            }
        }
        Ok(())
    }

    fn try_send(&self, data: Bytes) -> std::result::Result<(), clasp_transport::TransportError> {
        // For UDP, we use blocking send in a blocking manner is not ideal
        // In practice, UDP sends are fast enough that this works
        let socket = self.socket.read().clone();
        if let Some(socket) = socket {
            if let Ok((msg, _)) = codec::decode(&data) {
                if let Some(osc_data) = clasp_to_osc(&msg, &self.namespace) {
                    // Use try_send equivalent - for UDP this is effectively instant
                    let _ = socket.try_send_to(&osc_data, self.peer_addr);
                }
            }
        }
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.socket.read().is_some()
    }

    async fn close(&self) -> std::result::Result<(), clasp_transport::TransportError> {
        // UDP socket doesn't need explicit close
        Ok(())
    }
}

/// Convert CLASP message to OSC packet bytes, taking the adapter's
/// namespace prefix off the address
fn clasp_to_osc(msg: &Message, namespace: &str) -> Option<Vec<u8>> {
    let (address, value) = match msg {
        Message::Set(set) => (&set.address, &set.value),
        Message::Publish(pub_msg) => {
            if let Some(val) = &pub_msg.value {
                (&pub_msg.address, val)
            } else {
                return None;
            }
        }
        _ => return None,
    };

    // Strip the namespace (it used to be a fixed "/osc", whatever the
    // namespace was) to get the OSC address
    let osc_addr = address
        .strip_prefix(namespace)
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(address)
        .to_string();

    let args = value_to_osc_args(value);
    let msg = OscMessage {
        addr: osc_addr,
        args,
    };

    rosc::encoder::encode(&OscPacket::Message(msg)).ok()
}

#[cfg(test)]
mod tests;
