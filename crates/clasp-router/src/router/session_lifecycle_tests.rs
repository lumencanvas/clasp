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
pub(super) struct Peer {
    /// Feeds the router's read loop. `is_closed()` turns true once the
    /// connection task has exited and dropped its receiver.
    inbound: mpsc::Sender<TransportEvent>,
    pub(super) sent: Arc<parking_lot::Mutex<Vec<Message>>>,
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
    pub(super) async fn connect_with_token(router: &Router, token: Option<String>) -> Self {
        Self::connect_with(router, vec![], token).await
    }

    /// Open a connection whose HELLO lists `features` and presents
    /// `token`, and complete the handshake.
    async fn connect_with(router: &Router, features: Vec<String>, token: Option<String>) -> Self {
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

    pub(super) async fn send(&self, msg: Message) {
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

pub(super) async fn eventually(check: impl Fn() -> bool) -> bool {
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
        eventually(|| router.state.get("/sensor/temp") == Some(clasp_core::Value::Int(7))).await,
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

pub(super) fn authenticated_router(tokens: &[(&str, &str, Option<Duration>)]) -> Router {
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

pub(super) const TOKEN_A: &str = "cpsk_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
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

    let refused = |pattern: &str| {
        peer.sent.lock().iter().any(|m| {
            matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(pattern))
        })
    };

    // `x**` is one segment to the trie, but its snapshot and replay are
    // expanded by glob_match, where it crosses segments.
    for (id, pattern) in [(1, "/public/**"), (3, "/public/x**")] {
        peer.send(subscribe(id, pattern)).await;
        assert!(eventually(|| refused(pattern)).await, "{pattern}");
    }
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

    for pattern in ["/public/**", "/public/x**"] {
        peer.send(replay(pattern)).await;
        assert!(eventually(|| refused(pattern)).await, "{pattern}");
    }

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
                let mut found: Vec<String> = r.signals.iter().map(|s| s.address.clone()).collect();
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
