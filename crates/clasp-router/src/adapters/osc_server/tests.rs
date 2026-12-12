use super::*;

#[test]
fn test_osc_args_to_value() {
    // Single int
    let args = vec![OscType::Int(42)];
    let value = osc_args_to_value(&args);
    assert!(matches!(value, Value::Int(42)));

    // Multiple args become array
    let args = vec![
        OscType::Float(1.0),
        OscType::Float(2.0),
        OscType::Float(3.0),
    ];
    let value = osc_args_to_value(&args);
    assert!(matches!(value, Value::Array(_)));
}

async fn osc_adapter() -> (
    Arc<OscServerAdapter>,
    Arc<DashMap<SessionId, Arc<Session>>>,
    UdpSocket,
    String,
) {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let sessions = Arc::new(DashMap::new());
    let adapter = Arc::new(OscServerAdapter::new(
        OscServerConfig {
            bind_addr: addr.clone(),
            ..OscServerConfig::default()
        },
        Arc::clone(&sessions),
        Arc::new(SubscriptionManager::new()),
        Arc::new(RouterState::new()),
    ));
    let serving = Arc::clone(&adapter);
    tokio::spawn(async move { serving.serve().await });
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    (adapter, sessions, peer, addr)
}

async fn send_fader(peer: &UdpSocket, addr: &str) {
    let packet = rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: "/fader/1".to_string(),
        args: vec![OscType::Float(0.5)],
    }))
    .unwrap();
    peer.send_to(&packet, addr).await.unwrap();
}

/// Send until the adapter, which binds asynchronously, has made a session.
async fn first_session(
    peer: &UdpSocket,
    addr: &str,
    sessions: &DashMap<SessionId, Arc<Session>>,
) -> bool {
    for _ in 0..200 {
        send_fader(peer, addr).await;
        if !sessions.is_empty() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

async fn wait_for(check: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    check()
}

/// An OSC packet is activity for the router's idle sweep, which cannot
/// probe an OSC peer with a CLASP PING.
#[tokio::test]
async fn osc_packet_is_activity_for_the_router_session() {
    let (_adapter, sessions, peer, addr) = osc_adapter().await;
    assert!(first_session(&peer, &addr, &sessions).await);
    let session = sessions.iter().next().unwrap().value().clone();
    // Let any packet still in flight from the loop above land first.
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(session.idle_duration() >= Duration::from_millis(300));
    send_fader(&peer, &addr).await;
    assert!(
        wait_for(|| session.idle_duration() < Duration::from_millis(200)).await,
        "an OSC packet must count as activity"
    );
}

/// After the router's idle sweep evicts a peer's CLASP session, the
/// peer's next packet gets a new session instead of the evicted one.
#[tokio::test]
async fn osc_peer_gets_a_new_session_after_eviction() {
    let (_adapter, sessions, peer, addr) = osc_adapter().await;
    assert!(first_session(&peer, &addr, &sessions).await);
    let first = sessions.iter().next().unwrap().key().clone();
    // What the sweep's teardown does to the shared map.
    sessions.remove(&first);

    send_fader(&peer, &addr).await;
    assert!(
        wait_for(|| sessions.len() == 1).await,
        "the next packet must create a session"
    );
    let second = sessions.iter().next().unwrap().key().clone();
    assert_ne!(first, second);
}

/// OSC addresses are held to the CLASP address limits.
#[tokio::test]
async fn an_osc_address_over_the_limit_is_not_applied() {
    let (adapter, sessions, peer, addr) = osc_adapter().await;
    assert!(first_session(&peer, &addr, &sessions).await);
    let long = format!("/{}", "x".repeat(clasp_core::limits::MAX_ADDRESS_BYTES));
    let packet = rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: long.clone(),
        args: vec![OscType::Int(1)],
    }))
    .unwrap();
    peer.send_to(&packet, &addr).await.unwrap();
    // A packet sent after it lands after it.
    let ok = rosc::encoder::encode(&OscPacket::Message(OscMessage {
        addr: "/after".to_string(),
        args: vec![OscType::Int(2)],
    }))
    .unwrap();
    peer.send_to(&ok, &addr).await.unwrap();
    let ns = adapter.config.namespace.clone();
    assert!(wait_for(|| adapter.state.get(&format!("{ns}/after")).is_some()).await);
    assert!(adapter.state.get(&format!("{ns}{long}")).is_none());
}

/// The router's rate limit holds OSC peers too.
#[tokio::test]
async fn osc_peers_are_held_to_the_rate_limit() {
    let (adapter, sessions, peer, addr) = osc_adapter().await;
    assert!(first_session(&peer, &addr, &sessions).await);
    // Let the faders first_session sent arrive before the limit is set.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let session = sessions.iter().next().unwrap().value().clone();
    session.set_rate_limit(crate::RateLimit::new(5, 5));
    for i in 0..10 {
        let msg = OscMessage {
            addr: format!("/r{i}"),
            args: vec![OscType::Int(i)],
        };
        let packet = rosc::encoder::encode(&OscPacket::Message(msg)).unwrap();
        peer.send_to(&packet, &addr).await.unwrap();
    }
    let ns = adapter.config.namespace.clone();
    let applied = || {
        (0..10)
            .filter(|i| adapter.state.get(&format!("{ns}/r{i}")).is_some())
            .count()
    };
    assert!(wait_for(|| applied() >= 5).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        (5..=6).contains(&applied()),
        "{} of 10 were applied",
        applied()
    );
}

#[test]
fn test_value_to_osc_args() {
    let value = Value::Float(42.5);
    let args = value_to_osc_args(&value);
    assert_eq!(args.len(), 1);
    assert!(matches!(args[0], OscType::Float(f) if (f - 42.5).abs() < 0.001));
}
