use super::*;
use clasp_core::Value;

/// A running adapter that requires a token, and the state it writes to.
struct AuthHarness {
    addr: String,
    state: Arc<RouterState>,
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: Arc<SubscriptionManager>,
    _adapter: Arc<MqttServerAdapter>,
}

const TOKEN: &str = "cpsk_mqttmqttmqttmqttmqttmqttmqttmqtt";

async fn auth_harness(scopes: &str, ttl: Option<Duration>) -> AuthHarness {
    auth_harness_with(scopes, ttl, |adapter| adapter).await
}

/// As [`auth_harness`], with `customize` applied to the adapter before it
/// serves.
async fn auth_harness_with(
    scopes: &str,
    ttl: Option<Duration>,
    customize: impl FnOnce(MqttServerAdapter) -> MqttServerAdapter,
) -> AuthHarness {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let cpsk = clasp_core::CpskValidator::new();
    let mut info = TokenInfo::new(
        TOKEN.to_string(),
        clasp_core::security::parse_scopes(scopes).unwrap(),
    );
    if let Some(ttl) = ttl {
        info = info.with_expires_in(ttl);
    }
    cpsk.register(TOKEN.to_string(), info);
    let sessions = Arc::new(DashMap::new());
    let state = Arc::new(RouterState::new());
    let subscriptions = Arc::new(SubscriptionManager::new());
    let adapter = Arc::new(customize(
        MqttServerAdapter::new(
            MqttServerConfig {
                bind_addr: addr.clone(),
                require_auth: true,
                ..MqttServerConfig::default()
            },
            Arc::clone(&sessions),
            Arc::clone(&subscriptions),
            Arc::clone(&state),
        )
        .with_validator(Arc::new(cpsk)),
    ));
    let serving = Arc::clone(&adapter);
    tokio::spawn(async move { serving.serve().await });
    AuthHarness {
        addr,
        state,
        sessions,
        subscriptions,
        _adapter: adapter,
    }
}

/// Connect with the test token and wait for CONNACK.
async fn connect(addr: &str) -> (TcpStream, BytesMut) {
    let mut stream = None;
    for _ in 0..100 {
        if let Ok(s) = TcpStream::connect(addr).await {
            stream = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut stream = stream.expect("adapter listening");
    let mut connect = mqttbytes::v4::Connect::new("tester");
    connect.set_login("user", TOKEN);
    let mut buf = BytesMut::new();
    connect.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    let mut read = BytesMut::new();
    match next_packet(&mut stream, &mut read).await {
        Some(Packet::ConnAck(ack)) => assert_eq!(ack.code, ConnectReturnCode::Success),
        other => panic!("expected CONNACK, got {other:?}"),
    }
    (stream, read)
}

async fn next_packet(stream: &mut TcpStream, read: &mut BytesMut) -> Option<Packet> {
    loop {
        match mqttbytes::v4::read(read, 65535) {
            Ok(packet) => return Some(packet),
            Err(mqttbytes::Error::InsufficientBytes(_)) => {}
            Err(e) => panic!("parse error: {e}"),
        }
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read_buf(read))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
    }
}

/// Whether the server closes the connection (end of stream) within two
/// seconds. A read that only times out is not a close.
async fn closed_by_server(stream: &mut TcpStream, read: &mut BytesMut) -> bool {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match stream.read_buf(read).await {
                Ok(0) | Err(_) => return,
                Ok(_) => read.clear(),
            }
        }
    })
    .await
    .is_ok()
}

async fn subscribe(stream: &mut TcpStream, read: &mut BytesMut, topic: &str) -> bool {
    let mut sub = mqttbytes::v4::Subscribe::new(topic, QoS::AtMostOnce);
    sub.pkid = 1;
    let mut buf = BytesMut::new();
    sub.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    loop {
        match next_packet(stream, read).await {
            Some(Packet::SubAck(ack)) => {
                return matches!(ack.return_codes[0], SubscribeReasonCode::Success(_))
            }
            Some(_) => continue,
            None => panic!("connection closed before SUBACK"),
        }
    }
}

async fn publish(stream: &mut TcpStream, read: &mut BytesMut, topic: &str) {
    publish_payload(stream, read, topic, b"1").await;
}

/// PUBLISH `payload` at QoS 1 and wait for its PUBACK.
async fn publish_payload(stream: &mut TcpStream, read: &mut BytesMut, topic: &str, payload: &[u8]) {
    let mut publish = Publish::new(topic, QoS::AtLeastOnce, payload.to_vec());
    publish.pkid = 7;
    let mut buf = BytesMut::new();
    publish.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    loop {
        match next_packet(stream, read).await {
            Some(Packet::PubAck(ack)) if ack.pkid == 7 => return,
            Some(_) => continue,
            None => panic!("connection closed before PUBACK"),
        }
    }
}

/// An MQTT client is held to its token's scopes, as a CLASP client is:
/// no subscription or write outside them.
#[tokio::test]
async fn mqtt_client_is_held_to_its_token_scopes() {
    let h = auth_harness("read:/mqtt/open/**,write:/mqtt/open/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;

    assert!(subscribe(&mut stream, &mut read, "open/#").await);
    assert!(!subscribe(&mut stream, &mut read, "secret/#").await);
    assert!(!subscribe(&mut stream, &mut read, "#").await);

    publish(&mut stream, &mut read, "open/x").await;
    publish(&mut stream, &mut read, "secret/x").await;
    assert!(h.state.get("/mqtt/open/x").is_some());
    assert!(
        h.state.get("/mqtt/secret/x").is_none(),
        "a write outside the token's scope must not be applied"
    );
}

/// A filter must fit inside the token's read scope: `#` reaches every
/// depth, which a one-level scope does not cover.
#[tokio::test]
async fn mqtt_filter_wider_than_the_read_scope_is_refused() {
    let h = auth_harness("read:/mqtt/open/*", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;

    assert!(subscribe(&mut stream, &mut read, "open/+").await);
    assert!(!subscribe(&mut stream, &mut read, "open/#").await);
}

/// Refuses writes under /mqtt/guarded, whoever makes them.
struct GuardedPrefix;

impl WriteValidator for GuardedPrefix {
    fn validate_write(
        &self,
        address: &str,
        _value: &Value,
        _session: &Session,
        _state: &RouterState,
    ) -> std::result::Result<(), String> {
        if address.starts_with("/mqtt/guarded/") {
            Err("guarded".to_string())
        } else {
            Ok(())
        }
    }
}

/// The router's write validator (app-config write rules in the relay)
/// applies to MQTT PUBLISH as it does to a CLASP SET. The scopes alone
/// would allow both writes.
#[tokio::test]
async fn mqtt_publish_is_held_to_the_write_validator() {
    let h = auth_harness_with("write:/mqtt/**", None, |adapter| {
        adapter.with_write_validator(Arc::new(GuardedPrefix))
    })
    .await;
    let (mut stream, mut read) = connect(&h.addr).await;

    publish(&mut stream, &mut read, "open/x").await;
    publish(&mut stream, &mut read, "guarded/x").await;
    assert!(h.state.get("/mqtt/open/x").is_some());
    assert!(
        h.state.get("/mqtt/guarded/x").is_none(),
        "a write the validator refuses must not be applied"
    );
}

/// The router hands its write validator to the MQTT adapter it starts.
#[tokio::test]
async fn router_applies_its_write_validator_to_mqtt() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let cpsk = clasp_core::CpskValidator::new();
    cpsk.register(
        TOKEN.to_string(),
        TokenInfo::new(
            TOKEN.to_string(),
            clasp_core::security::parse_scopes("write:/mqtt/**").unwrap(),
        ),
    );
    let mut router = crate::Router::new(crate::RouterConfig {
        security_mode: clasp_core::SecurityMode::Authenticated,
        ..crate::RouterConfig::default()
    })
    .with_validator(cpsk);
    router.set_write_validator(GuardedPrefix);
    let router = Arc::new(router);
    let serving = Arc::clone(&router);
    let mqtt_addr = addr.clone();
    tokio::spawn(async move {
        serving
            .serve_all(crate::MultiProtocolConfig {
                mqtt: Some(MqttServerConfig {
                    bind_addr: mqtt_addr,
                    ..MqttServerConfig::default()
                }),
                ..crate::MultiProtocolConfig::default()
            })
            .await
    });

    let (mut stream, mut read) = connect(&addr).await;
    publish(&mut stream, &mut read, "open/x").await;
    publish(&mut stream, &mut read, "guarded/x").await;
    assert!(router.state().get("/mqtt/open/x").is_some());
    assert!(router.state().get("/mqtt/guarded/x").is_none());
    router.stop();
}

/// An MQTT publish sets a param, so a write scope limited to other
/// signal types does not cover it.
#[tokio::test]
async fn mqtt_publish_needs_a_scope_that_writes_params() {
    let h = auth_harness("write[event|stream]:/mqtt/**,write[param]:/mqtt/p/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;

    publish(&mut stream, &mut read, "p/x").await;
    publish(&mut stream, &mut read, "e/x").await;
    assert!(h.state.get("/mqtt/p/x").is_some());
    assert!(h.state.get("/mqtt/e/x").is_none());
}

/// Topics and filters are held to the CLASP address limits, as CLASP
/// messages are when they are decoded.
#[tokio::test]
async fn mqtt_topics_over_the_address_limits_are_refused() {
    use clasp_core::limits::{MAX_ADDRESS_BYTES, MAX_SEGMENTS};
    let h = auth_harness("read:/mqtt/**,write:/mqtt/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;

    let long = "x".repeat(MAX_ADDRESS_BYTES);
    publish(&mut stream, &mut read, &long).await;
    assert!(h.state.get(&format!("/mqtt/{long}")).is_none());

    // With the `/mqtt` namespace this is one segment over the limit.
    let deep = vec!["s"; MAX_SEGMENTS].join("/");
    assert!(!subscribe(&mut stream, &mut read, &deep).await);

    publish(&mut stream, &mut read, "ok").await;
    assert!(h.state.get("/mqtt/ok").is_some());
}

/// The router's rate limit holds MQTT clients too: past the burst,
/// PUBLISHes are acknowledged and dropped and SUBSCRIBEs fail.
#[tokio::test]
async fn mqtt_clients_are_held_to_the_rate_limit() {
    let h = auth_harness_with("read:/mqtt/**,write:/mqtt/**", None, |adapter| {
        let deliverer = adapter.deliverer.clone();
        adapter.with_deliverer(deliverer.with_rate_limit(crate::RateLimit::new(5, 5)))
    })
    .await;
    let (mut stream, mut read) = connect(&h.addr).await;
    for i in 0..10 {
        publish(&mut stream, &mut read, &format!("r{i}")).await;
    }
    let applied = (0..10)
        .filter(|i| h.state.get(&format!("/mqtt/r{i}")).is_some())
        .count();
    assert!((5..=6).contains(&applied), "{applied} of 10 were applied");
    assert!(!subscribe(&mut stream, &mut read, "r/#").await);
}

/// An MQTT connection holds at most the router's per-session number of
/// subscriptions, as a CLASP session does. Replacing a filter it holds
/// does not count. Before, MQTT had no limit at all.
#[tokio::test]
async fn mqtt_subscriptions_are_capped_per_connection() {
    let h = auth_harness_with("read:/mqtt/**,write:/mqtt/**", None, |adapter| {
        let deliverer = adapter.deliverer.clone();
        adapter.with_deliverer(deliverer.with_max_subscriptions(3))
    })
    .await;
    let (mut stream, mut read) = connect(&h.addr).await;
    for i in 0..3 {
        assert!(subscribe(&mut stream, &mut read, &format!("s{i}")).await);
    }
    assert!(!subscribe(&mut stream, &mut read, "s3").await);
    assert!(subscribe(&mut stream, &mut read, "s0").await);
}

/// Clamps floats to at most 1.0.
struct ClampToOne;

impl crate::SignalTransform for ClampToOne {
    fn transform(&self, _address: &str, value: &Value) -> Option<Value> {
        match value {
            Value::Float(f) if *f > 1.0 => Some(Value::Float(1.0)),
            _ => None,
        }
    }
}

/// The router's signal transforms apply to MQTT PUBLISH, as to a CLASP
/// SET. Before, MQTT writes were stored untransformed.
#[tokio::test]
async fn mqtt_writes_pass_the_signal_transforms() {
    let h = auth_harness_with("read:/mqtt/**,write:/mqtt/**", None, |adapter| {
        adapter.with_transforms(Arc::new(ClampToOne))
    })
    .await;
    let (mut stream, mut read) = connect(&h.addr).await;
    publish_payload(&mut stream, &mut read, "level", b"7.5").await;
    assert_eq!(h.state.get("/mqtt/level"), Some(Value::Float(1.0)));
}

/// A TCP connection to the adapter, without CONNECT.
async fn raw(addr: &str) -> TcpStream {
    for _ in 0..100 {
        if let Ok(stream) = TcpStream::connect(addr).await {
            return stream;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("adapter not listening");
}

/// A malformed packet closes the connection. It used to stay in the read
/// buffer, failing every later parse while the buffer grew.
#[tokio::test]
async fn a_malformed_packet_closes_the_connection() {
    let h = auth_harness("read:/mqtt/**,write:/mqtt/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    // Packet type 0 is reserved and never valid.
    stream.write_all(&[0x00, 0x00]).await.unwrap();
    assert!(closed_by_server(&mut stream, &mut read).await);
}

#[tokio::test]
async fn disconnect_closes_the_connection() {
    let h = auth_harness("read:/mqtt/**,write:/mqtt/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    let mut buf = BytesMut::new();
    mqttbytes::v4::Disconnect.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    assert!(closed_by_server(&mut stream, &mut read).await);
}

#[tokio::test]
async fn a_connection_that_never_sends_connect_is_closed() {
    let h = auth_harness_with("read:/**", None, |adapter| {
        adapter.with_connect_timeout(Duration::from_millis(300))
    })
    .await;
    let mut stream = raw(&h.addr).await;
    assert!(closed_by_server(&mut stream, &mut BytesMut::new()).await);
}

/// The client cap counts connections: ones that have not sent CONNECT,
/// and ones reusing a client id, which used to replace each other in the
/// count.
#[tokio::test]
async fn the_client_cap_counts_connections() {
    let h = auth_harness_with("read:/**", None, |mut adapter| {
        adapter.config.max_clients = 2;
        adapter
    })
    .await;
    // Both use the client id "tester".
    let _first = connect(&h.addr).await;
    let _second = connect(&h.addr).await;
    let mut third = raw(&h.addr).await;
    assert!(closed_by_server(&mut third, &mut BytesMut::new()).await);
}

/// The MQTT connection ends when its token expires.
#[tokio::test]
async fn mqtt_connection_ends_when_its_token_expires() {
    let h = auth_harness("read:/**,write:/**", Some(Duration::from_millis(300))).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    assert_eq!(h.sessions.len(), 1);
    let closed = closed_by_server(&mut stream, &mut read).await;
    assert!(closed, "connection must close at token expiry");
    assert_eq!(h.sessions.len(), 0);
}

/// MQTT traffic, a PINGREQ included, is activity for the router's idle
/// sweep. Without it a client that only publishes looks idle to the
/// router, cannot answer the CLASP PING probe, and is disconnected.
#[tokio::test]
async fn mqtt_traffic_is_activity_for_the_router_session() {
    let h = auth_harness("read:/**,write:/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    let session = h.sessions.iter().next().unwrap().value().clone();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(session.idle_duration() >= Duration::from_millis(300));

    let mut buf = BytesMut::new();
    mqttbytes::v4::PingReq.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    loop {
        match next_packet(&mut stream, &mut read).await {
            Some(Packet::PingResp) => break,
            Some(_) => continue,
            None => panic!("connection closed before PINGRESP"),
        }
    }
    assert!(
        session.idle_duration() < Duration::from_millis(200),
        "a PINGREQ must count as activity, idle for {:?}",
        session.idle_duration()
    );
}

/// UNSUBSCRIBE removes the subscription, and subscribing to a filter
/// again replaces it rather than adding a second one. Both used to leave
/// subscriptions behind, so an unsubscribed client kept receiving.
#[tokio::test]
async fn unsubscribe_removes_and_resubscribe_replaces() {
    let h = auth_harness("read:/**,write:/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    assert!(subscribe(&mut stream, &mut read, "a/#").await);
    assert!(subscribe(&mut stream, &mut read, "a/#").await);
    assert!(subscribe(&mut stream, &mut read, "b/#").await);
    assert_eq!(
        h.subscriptions.len(),
        4,
        "the same filter twice is one subscription (each `x/#` with its parent topic)"
    );

    let mut unsub = mqttbytes::v4::Unsubscribe::new("a/#");
    unsub.pkid = 3;
    let mut buf = BytesMut::new();
    unsub.write(&mut buf).unwrap();
    stream.write_all(&buf).await.unwrap();
    loop {
        match next_packet(&mut stream, &mut read).await {
            Some(Packet::UnsubAck(_)) => break,
            Some(_) => continue,
            None => panic!("connection closed before UNSUBACK"),
        }
    }
    assert_eq!(h.subscriptions.len(), 2, "a/# is gone, b/# stays");
    for address in ["/mqtt/a/x", "/mqtt/a"] {
        assert!(h.subscriptions.find_subscribers(address, None).is_empty());
    }
}

/// `a/#` also matches `a` itself (MQTT 3.1.1, 4.7.1.2): its retained
/// state and its live writes, when the token may read it.
#[tokio::test]
async fn a_multilevel_filter_also_matches_its_parent_topic() {
    async fn retained(stream: &mut TcpStream, read: &mut BytesMut, filter: &str) -> Vec<String> {
        let mut sub = mqttbytes::v4::Subscribe::new(filter, QoS::AtMostOnce);
        sub.pkid = 1;
        let mut buf = BytesMut::new();
        sub.write(&mut buf).unwrap();
        stream.write_all(&buf).await.unwrap();
        let mut topics = Vec::new();
        loop {
            match next_packet(stream, read).await {
                Some(Packet::Publish(p)) => topics.push(p.topic),
                Some(Packet::SubAck(_)) => break,
                Some(_) => continue,
                None => panic!("connection closed before SUBACK"),
            }
        }
        topics.sort();
        topics
    }
    for (scopes, parent_readable) in [("read:/**", true), ("read:/mqtt/a/**", false)] {
        let h = auth_harness(scopes, None).await;
        let seed = "seed".to_string();
        for address in ["/mqtt/a", "/mqtt/a/x"] {
            h.state
                .set(address, Value::Int(1), &seed, None, false, false, None)
                .unwrap();
        }
        let (mut stream, mut read) = connect(&h.addr).await;

        let topics = retained(&mut stream, &mut read, "a/#").await;
        let parent = h.subscriptions.find_subscribers("/mqtt/a", None);
        if parent_readable {
            assert_eq!(topics, ["a", "a/x"]);
            assert_eq!(parent.len(), 1);
        } else {
            assert_eq!(topics, ["a/x"], "{scopes}");
            assert!(parent.is_empty(), "{scopes}");
        }
        assert_eq!(h.subscriptions.find_subscribers("/mqtt/a/x", None).len(), 1);
    }
}

/// A filter whose parent topic cannot be held, because the pod is at its
/// bus subject limit, is refused whole: nothing of it stays, so the subject
/// it took is free again.
#[tokio::test]
async fn a_filter_whose_parent_topic_cannot_be_held_is_refused() {
    struct ActiveBus;
    #[async_trait::async_trait]
    impl clasp_bus::SignalBus for ActiveBus {
        async fn publish(&self, _: &str, _: bytes::Bytes) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn subscribe(&self, _: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        async fn unsubscribe(&self, _: &str) -> clasp_bus::BusResult<()> {
            Ok(())
        }
        fn is_local(&self) -> bool {
            false
        }
    }
    let interest = Arc::new(BusInterest::new(Arc::new(ActiveBus)));
    // `a/#` needs two subjects, `clasp.mqtt.a.>` and `clasp.mqtt.a`.
    interest.set_max_subjects(1);
    let bus = Arc::clone(&interest);
    let h = auth_harness_with("read:/**", None, |adapter| adapter.with_bus(bus)).await;
    let (mut stream, mut read) = connect(&h.addr).await;

    assert!(!subscribe(&mut stream, &mut read, "a/#").await);
    assert_eq!(h.subscriptions.len(), 0);
    assert!(
        subscribe(&mut stream, &mut read, "b/+").await,
        "the refused filter released its subject"
    );
}

/// A session the router evicts (the token recheck found the token
/// revoked) ends the MQTT connection too.
#[tokio::test]
async fn mqtt_connection_ends_when_the_router_evicts_its_session() {
    let h = auth_harness("read:/**,write:/**", None).await;
    let (mut stream, mut read) = connect(&h.addr).await;
    let session = h.sessions.iter().next().unwrap().value().clone();
    session.evict();
    let closed = closed_by_server(&mut stream, &mut read).await;
    assert!(closed, "connection must close on eviction");
}

#[test]
fn test_topic_to_clasp_pattern() {
    assert_eq!(
        mqtt_topic_to_clasp_pattern("/mqtt", "sensors/temp"),
        "/mqtt/sensors/temp"
    );
    assert_eq!(
        mqtt_topic_to_clasp_pattern("/mqtt", "sensors/+/temp"),
        "/mqtt/sensors/*/temp"
    );
    assert_eq!(
        mqtt_topic_to_clasp_pattern("/mqtt", "sensors/#"),
        "/mqtt/sensors/**"
    );
}

#[test]
fn test_address_to_topic() {
    assert_eq!(
        clasp_address_to_mqtt_topic("/mqtt", "/mqtt/sensors/temp"),
        "sensors/temp"
    );
}

#[test]
fn test_payload_parsing() {
    // Number
    let value = mqtt_payload_to_value(b"42.5");
    assert!(matches!(value, Value::Float(f) if (f - 42.5).abs() < 0.001));

    // Boolean
    let value = mqtt_payload_to_value(b"true");
    assert!(matches!(value, Value::Bool(true)));

    // JSON
    let value = mqtt_payload_to_value(b"{\"temp\": 25}");
    assert!(matches!(value, Value::Map(_)));

    // String
    let value = mqtt_payload_to_value(b"hello world");
    assert!(matches!(value, Value::String(s) if s == "hello world"));
}

/// A QoS 1 PUBLISH the store refuses (here a param another writer holds
/// locked) is still acknowledged, or the client resends it forever and its
/// in-flight window fills.
#[tokio::test]
async fn a_publish_the_store_refuses_is_acknowledged() {
    let h = auth_harness("write:/mqtt/**", None).await;
    h.state
        .set(
            "/mqtt/held",
            Value::Int(1),
            &"other".to_string(),
            None,
            true,
            false,
            None,
        )
        .unwrap();
    let (mut stream, mut read) = connect(&h.addr).await;
    publish(&mut stream, &mut read, "held").await;
    assert_eq!(h.state.get("/mqtt/held"), Some(Value::Int(1)));
}
