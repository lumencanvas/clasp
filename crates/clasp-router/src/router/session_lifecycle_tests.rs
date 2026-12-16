//! A session's life: the idle sweep, disconnects and eviction.

use super::peer_harness::*;
use super::*;
use crate::test_fakes::ActiveBus;
use clasp_core::{HelloMessage, SubscribeMessage};
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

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
    evict_idle_sessions(timeout, router.holdings()).await
}

/// A session the idle sweep evicts gives up its param locks, as one that
/// disconnects does: the sweep takes it out of the map before the teardown.
#[tokio::test]
async fn idle_sweep_releases_a_sessions_locks() {
    let router = Router::default();
    let peer = Peer::connect(&router).await;
    peer.send(Message::Set(clasp_core::SetMessage {
        address: "/fixture/1".to_string(),
        value: clasp_core::Value::Int(1),
        revision: None,
        lock: true,
        unlock: false,
        ttl: None,
    }))
    .await;
    let locked = || {
        router
            .state
            .get_state("/fixture/1")
            .is_some_and(|p| p.lock_holder.is_some())
    };
    assert!(eventually(locked).await, "locked");

    assert_eq!(sweep(&router, Duration::ZERO).await, 0, "probed first");
    assert_eq!(sweep(&router, Duration::ZERO).await, 1);
    assert!(!locked(), "the evicted session still holds its lock");
    assert_eq!(
        router.state.get("/fixture/1"),
        Some(clasp_core::Value::Int(1))
    );
}

/// A lock that a session's write takes after the session was torn down
/// (the write was still in flight when the idle sweep, a token recheck or
/// an eviction ended it) ends too: the teardown had nothing to release.
#[tokio::test]
async fn a_lock_landing_after_its_sessions_teardown_is_released() {
    let router = Router::default();
    let peer = Peer::connect(&router).await;
    let session = Arc::clone(router.sessions.iter().next().unwrap().value());
    router.sessions.remove(&session.id);
    router.holdings().teardown_removed(&session).await;

    peer.send(Message::Set(clasp_core::SetMessage {
        address: "/fixture/2".to_string(),
        value: clasp_core::Value::Int(1),
        revision: None,
        lock: true,
        unlock: false,
        ttl: None,
    }))
    .await;
    assert!(
        eventually(|| router.state.get("/fixture/2").is_some()).await,
        "applied"
    );
    let param = router.state.get_state("/fixture/2").unwrap();
    assert_eq!(param.lock_holder, None, "the lock outlived its session");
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

    let evicted = evict_if_still_idle(&listed[0], Duration::ZERO, router.holdings()).await;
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

// ---- Resumable subscriptions (event log) ----
