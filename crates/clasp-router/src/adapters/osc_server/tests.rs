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
    osc_adapter_with(|_| {}).await
}

async fn osc_adapter_with(
    configure: impl FnOnce(&mut OscServerConfig),
) -> (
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
    let mut config = OscServerConfig {
        bind_addr: addr.clone(),
        ..OscServerConfig::default()
    };
    configure(&mut config);
    let adapter = Arc::new(OscServerAdapter::new(
        config,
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

/// `message` wrapped in `depth` bundles.
fn nested(depth: usize, message: &OscMessage) -> Vec<u8> {
    let mut packet = rosc::encoder::encode(&OscPacket::Message(message.clone())).unwrap();
    for _ in 0..depth {
        let mut bundle = b"#bundle\0".to_vec();
        bundle.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        bundle.extend_from_slice(&(packet.len() as u32).to_be_bytes());
        bundle.extend_from_slice(&packet);
        packet = bundle;
    }
    packet
}

fn int_message(addr: &str) -> OscMessage {
    OscMessage {
        addr: addr.to_string(),
        args: vec![OscType::Int(1)],
    }
}

/// Bundles nested thousands deep in one datagram used to recurse in the
/// decoder until the stack overflowed, which aborts the process.
#[tokio::test]
async fn deeply_nested_bundles_are_dropped() {
    let (adapter, sessions, peer, addr) = osc_adapter().await;
    assert!(first_session(&peer, &addr, &sessions).await);
    // 400 deep fits the 9216-byte datagrams macOS allows; Linux takes
    // 3000 in one datagram.
    let deep = nested(400, &int_message("/deep"));
    assert!(deep.len() < 9216);
    peer.send_to(&deep, &addr).await.unwrap();
    let shallow = nested(2, &int_message("/shallow"));
    peer.send_to(&shallow, &addr).await.unwrap();
    let ns = adapter.config.namespace.clone();
    assert!(wait_for(|| adapter.state.get(&format!("{ns}/shallow")).is_some()).await);
    assert!(adapter.state.get(&format!("{ns}/deep")).is_none());
}

/// Every UDP source address used to become a session, without limit.
#[tokio::test]
async fn sessions_are_capped_per_source_ip_and_in_total() {
    let (adapter, sessions, first, addr) = osc_adapter_with(|c| c.max_sessions_per_ip = 2).await;
    assert!(first_session(&first, &addr, &sessions).await);
    let mut peers = vec![first];
    for _ in 0..3 {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        send_fader(&peer, &addr).await;
        peers.push(peer);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(adapter.session_count(), 2, "sessions past the per-IP cap");

    let (adapter, sessions, first, addr) = osc_adapter_with(|c| c.max_sessions = 1).await;
    assert!(first_session(&first, &addr, &sessions).await);
    let second = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    send_fader(&second, &addr).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(adapter.session_count(), 1, "sessions past the total cap");
}

/// A namespace written without its leading slash still makes addresses the
/// router accepts, and outgoing messages lose that namespace, not "/osc".
#[tokio::test]
async fn the_namespace_is_added_on_the_way_in_and_taken_off_on_the_way_out() {
    let (adapter, sessions, peer, addr) =
        osc_adapter_with(|c| c.namespace = "lights".to_string()).await;
    assert_eq!(adapter.config.namespace, "/lights");
    assert!(first_session(&peer, &addr, &sessions).await);
    assert!(wait_for(|| adapter.state.get("/lights/fader/1").is_some()).await);

    let set = |address: &str| {
        Message::Set(SetMessage {
            address: address.to_string(),
            value: Value::Int(1),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    };
    let osc_addr = |bytes: Vec<u8>| match rosc::decoder::decode_udp(&bytes).unwrap().1 {
        OscPacket::Message(m) => m.addr,
        OscPacket::Bundle(_) => panic!("a message, not a bundle"),
    };
    let out = clasp_to_osc(&set("/lights/dimmer/2"), "/lights").unwrap();
    assert_eq!(osc_addr(out), "/dimmer/2");
    // Only a whole leading segment is the namespace.
    let out = clasp_to_osc(&set("/lightsout/x"), "/lights").unwrap();
    assert_eq!(osc_addr(out), "/lightsout/x");
    let out = clasp_to_osc(&set("/a"), "").unwrap();
    assert_eq!(osc_addr(out), "/a");
}

/// An adapter changed by `customize` before it serves, and its state.
async fn osc_adapter_custom(
    customize: impl FnOnce(OscServerAdapter) -> OscServerAdapter,
) -> (Arc<OscServerAdapter>, Arc<RouterState>, UdpSocket, String) {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let state = Arc::new(RouterState::new());
    let adapter = Arc::new(customize(OscServerAdapter::new(
        OscServerConfig {
            bind_addr: addr.clone(),
            ..OscServerConfig::default()
        },
        Arc::new(DashMap::new()),
        Arc::new(SubscriptionManager::new()),
        Arc::clone(&state),
    )));
    let serving = Arc::clone(&adapter);
    tokio::spawn(async move { serving.serve().await });
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    (adapter, state, peer, addr)
}

/// Doubles floats.
struct Double;

impl crate::SignalTransform for Double {
    fn transform(&self, _address: &str, value: &Value) -> Option<Value> {
        match value {
            Value::Float(f) => Some(Value::Float(f * 2.0)),
            _ => None,
        }
    }
}

/// The router's signal transforms apply to OSC writes, as to a CLASP SET.
#[tokio::test]
async fn osc_writes_pass_the_signal_transforms() {
    let (_adapter, state, peer, addr) =
        osc_adapter_custom(|adapter| adapter.with_transforms(Arc::new(Double))).await;
    let stored = || state.get("/osc/fader/1");
    for _ in 0..200 {
        send_fader(&peer, &addr).await;
        if stored().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(stored(), Some(Value::Float(1.0)));
}

/// Refuses every write.
struct RefuseAll;

impl crate::WriteValidator for RefuseAll {
    fn validate_write(
        &self,
        _address: &str,
        _value: &Value,
        _session: &Session,
        _state: &RouterState,
    ) -> std::result::Result<(), String> {
        Err("refused".to_string())
    }
}

/// The application's write rules hold OSC writes, as MQTT and CLASP ones.
/// Before, OSC skipped them.
#[tokio::test]
async fn osc_writes_are_held_to_the_write_rules() {
    let (adapter, state, peer, addr) =
        osc_adapter_custom(|adapter| adapter.with_write_validator(Arc::new(RefuseAll))).await;
    // The peer has a session once the adapter has handled a packet.
    for _ in 0..200 {
        send_fader(&peer, &addr).await;
        if adapter.session_count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(adapter.session_count() > 0);
    send_fader(&peer, &addr).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(state.get("/osc/fader/1"), None);
}
