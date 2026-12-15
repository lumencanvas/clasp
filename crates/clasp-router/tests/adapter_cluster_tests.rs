//! MQTT, OSC and rule-engine traffic across pods.
//!
//! A message entering through the MQTT or OSC adapter, and the SETs and
//! PUBLISHes of a rule a write triggered, reach other pods as a CLASP SET
//! does. MQTT subscriptions and OSC auto-subscriptions register bus interest,
//! so writes on other pods reach those clients too.

#![cfg(all(feature = "mqtt-server", feature = "osc-server"))]

mod common;

use std::net::UdpSocket as StdUdpSocket;
use std::sync::Arc;
use std::time::Duration;

use bytes::BytesMut;
use clasp_client::Clasp;
use clasp_core::Value;
use clasp_router::adapters::{MqttServerConfig, OscServerConfig};
use clasp_router::{MultiProtocolConfig, Router};
use clasp_test_utils::{wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use common::{Cluster, Wiring};
use mqttbytes::v4::{Connect, Packet, Publish, Subscribe, SubscribeReasonCode, Unsubscribe};
use mqttbytes::QoS;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

const DEADLINE: Duration = Duration::from_secs(5);

/// The MQTT and OSC ports of one pod's adapters.
struct Adapters {
    mqtt: String,
    osc: String,
}

async fn free_tcp_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

fn free_udp_port() -> u16 {
    StdUdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Serve the MQTT and OSC adapters of `router` (OSC peers auto-subscribe to
/// their namespace).
async fn start_adapters(router: &Arc<Router>) -> Adapters {
    let adapters = Adapters {
        mqtt: format!("127.0.0.1:{}", free_tcp_port().await),
        osc: format!("127.0.0.1:{}", free_udp_port()),
    };
    let config = MultiProtocolConfig {
        mqtt: Some(MqttServerConfig {
            bind_addr: adapters.mqtt.clone(),
            ..Default::default()
        }),
        osc: Some(OscServerConfig {
            bind_addr: adapters.osc.clone(),
            auto_subscribe: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let router = Arc::clone(router);
    tokio::spawn(async move {
        let _ = router.serve_all(config).await;
    });
    adapters
}

async fn next_packet(stream: &mut TcpStream, read: &mut BytesMut) -> Option<Packet> {
    loop {
        match mqttbytes::v4::read(read, 65535) {
            Ok(packet) => return Some(packet),
            Err(mqttbytes::Error::InsufficientBytes(_)) => {}
            Err(e) => panic!("parse error: {e}"),
        }
        let n = tokio::time::timeout(DEADLINE, stream.read_buf(read))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
    }
}

async fn send(stream: &mut TcpStream, write: impl FnOnce(&mut BytesMut)) {
    let mut buf = BytesMut::new();
    write(&mut buf);
    stream.write_all(&buf).await.unwrap();
}

async fn mqtt_connect(addr: &str, client_id: &str) -> (TcpStream, BytesMut) {
    let mut stream = None;
    for _ in 0..200 {
        if let Ok(s) = TcpStream::connect(addr).await {
            stream = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut stream = stream.expect("MQTT adapter listening");
    send(&mut stream, |buf| {
        Connect::new(client_id).write(buf).unwrap();
    })
    .await;
    let mut read = BytesMut::new();
    match next_packet(&mut stream, &mut read).await {
        Some(Packet::ConnAck(_)) => {}
        other => panic!("expected CONNACK, got {other:?}"),
    }
    (stream, read)
}

async fn mqtt_subscribe(stream: &mut TcpStream, read: &mut BytesMut, filter: &str) {
    send(stream, |buf| {
        let mut sub = Subscribe::new(filter, QoS::AtMostOnce);
        sub.pkid = 1;
        sub.write(buf).unwrap();
    })
    .await;
    loop {
        match next_packet(stream, read).await {
            Some(Packet::SubAck(ack)) => {
                assert!(matches!(
                    ack.return_codes[0],
                    SubscribeReasonCode::Success(_)
                ));
                return;
            }
            Some(_) => continue,
            None => panic!("connection closed before SUBACK"),
        }
    }
}

async fn mqtt_publish(stream: &mut TcpStream, read: &mut BytesMut, topic: &str, payload: &str) {
    send(stream, |buf| {
        let mut publish = Publish::new(topic, QoS::AtLeastOnce, payload.to_string());
        publish.pkid = 7;
        publish.write(buf).unwrap();
    })
    .await;
    loop {
        match next_packet(stream, read).await {
            Some(Packet::PubAck(ack)) if ack.pkid == 7 => return,
            Some(_) => continue,
            None => panic!("connection closed before PUBACK"),
        }
    }
}

/// The next PUBLISH the client receives, as (topic, payload).
async fn mqtt_received(stream: &mut TcpStream, read: &mut BytesMut) -> Option<(String, String)> {
    loop {
        match next_packet(stream, read).await? {
            Packet::Publish(p) => {
                return Some((p.topic, String::from_utf8_lossy(&p.payload).to_string()))
            }
            _ => continue,
        }
    }
}

async fn subscribe_on(cluster: &Cluster, pod: &str, pattern: &str) -> (Clasp, ValueCollector) {
    let client = Clasp::connect_to(&cluster.pod(pod).url()).await.unwrap();
    let collector = ValueCollector::new();
    client
        .subscribe(pattern, collector.callback_ref())
        .await
        .unwrap();
    let ready = wait_for(
        || async { cluster.broker.interest_count(pod) > 0 },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(ready, "pod {pod} never took interest in {pattern}");
    (client, collector)
}

async fn has_interest(cluster: &Cluster, pod: &str, want: bool) -> bool {
    wait_for(
        || async { (cluster.broker.interest_count(pod) > 0) == want },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await
}

#[tokio::test]
async fn an_mqtt_publish_reaches_a_subscriber_on_another_pod() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let on_a = start_adapters(&cluster.pod("A").router).await;
    let (_sub, collector) = subscribe_on(&cluster, "B", "/mqtt/**").await;

    let (mut stream, mut read) = mqtt_connect(&on_a.mqtt, "sensor").await;
    mqtt_publish(&mut stream, &mut read, "sensors/temp", "21.5").await;

    assert!(
        collector.wait_for_count(1, DEADLINE).await,
        "the subscriber on B got nothing"
    );
    assert_eq!(
        collector.values(),
        vec![("/mqtt/sensors/temp".to_string(), Value::Float(21.5))]
    );
}

#[tokio::test]
async fn a_set_reaches_an_mqtt_subscriber_on_another_pod_until_it_leaves() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let on_b = start_adapters(&cluster.pod("B").router).await;

    let (mut stream, mut read) = mqtt_connect(&on_b.mqtt, "panel").await;
    mqtt_subscribe(&mut stream, &mut read, "lights/#").await;
    assert!(
        has_interest(&cluster, "B", true).await,
        "an MQTT subscription takes bus interest"
    );

    let writer = Clasp::connect_to(&cluster.pod("A").url()).await.unwrap();
    writer.set("/mqtt/lights/1", 0.5).await.unwrap();
    assert_eq!(
        mqtt_received(&mut stream, &mut read).await,
        Some(("lights/1".to_string(), "0.5".to_string()))
    );

    send(&mut stream, |buf| {
        let mut unsub = Unsubscribe::new("lights/#");
        unsub.pkid = 2;
        unsub.write(buf).unwrap();
    })
    .await;
    assert!(
        has_interest(&cluster, "B", false).await,
        "UNSUBSCRIBE releases the interest: {:?}",
        cluster.broker.interests("B")
    );

    // Subscribed again, then gone without a word: the interest goes with it.
    mqtt_subscribe(&mut stream, &mut read, "lights/#").await;
    assert!(has_interest(&cluster, "B", true).await);
    drop(stream);
    assert!(
        has_interest(&cluster, "B", false).await,
        "a closed MQTT connection releases its interest: {:?}",
        cluster.broker.interests("B")
    );
}

#[tokio::test]
async fn an_osc_message_reaches_a_subscriber_on_another_pod() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let on_a = start_adapters(&cluster.pod("A").router).await;
    let (_sub, collector) = subscribe_on(&cluster, "B", "/osc/**").await;

    let osc = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let packet = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
        addr: "/fader/1".to_string(),
        args: vec![rosc::OscType::Float(0.25)],
    }))
    .unwrap();
    // UDP to an adapter that may not be bound yet: send until it lands.
    let arrived = wait_for(
        || async {
            osc.send_to(&packet, &on_a.osc).await.unwrap();
            collector.count() > 0
        },
        Duration::from_millis(100),
        DEADLINE,
    )
    .await;
    assert!(arrived, "the subscriber on B got nothing");
    assert_eq!(
        collector.values()[0],
        ("/osc/fader/1".to_string(), Value::Float(0.25))
    );
}

#[tokio::test]
async fn a_set_reaches_an_osc_peer_on_another_pod() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let on_b = start_adapters(&cluster.pod("B").router).await;

    // A first datagram makes B a session for the peer, which auto-subscribes
    // to the OSC namespace and so takes bus interest.
    let osc = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let hello = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
        addr: "/hello".to_string(),
        args: vec![rosc::OscType::Int(1)],
    }))
    .unwrap();
    let joined = wait_for(
        || async {
            osc.send_to(&hello, &on_b.osc).await.unwrap();
            cluster.broker.interest_count("B") > 0
        },
        Duration::from_millis(100),
        DEADLINE,
    )
    .await;
    assert!(
        joined,
        "the OSC peer's auto-subscription takes bus interest"
    );

    let writer = Clasp::connect_to(&cluster.pod("A").url()).await.unwrap();
    writer.set("/osc/fader/2", 0.75).await.unwrap();

    let mut buf = [0u8; 1024];
    let received = tokio::time::timeout(DEADLINE, async {
        loop {
            let (n, _) = osc.recv_from(&mut buf).await.unwrap();
            if let Ok((_, rosc::OscPacket::Message(msg))) = rosc::decoder::decode_udp(&buf[..n]) {
                if msg.addr == "/fader/2" {
                    return msg;
                }
            }
        }
    })
    .await
    .expect("the OSC peer on B got nothing");
    assert_eq!(received.args, vec![rosc::OscType::Float(0.75)]);
}

#[cfg(feature = "rules")]
mod rules {
    use super::*;
    use clasp_core::SignalType;
    use clasp_rules::{Rule, RuleAction, RulesEngine, Trigger};

    /// Pod A runs one rule per pattern: a change that matches sets
    /// /out/level and publishes /out/fired.
    fn with_rules_on(id: &str, router: Router, patterns: &[&str]) -> Router {
        if id != "A" {
            return router;
        }
        let mut engine = RulesEngine::new();
        for pattern in patterns {
            engine.add_rule(relay_rule(pattern)).unwrap();
        }
        router.with_rules(engine)
    }

    fn with_rule(id: &str, router: Router) -> Router {
        with_rules_on(id, router, &["/in/**"])
    }

    fn relay_rule(pattern: &str) -> Rule {
        Rule {
            id: format!("relay {pattern}"),
            name: "relay it".to_string(),
            enabled: true,
            trigger: Trigger::OnChange {
                pattern: pattern.to_string(),
            },
            conditions: vec![],
            actions: vec![
                RuleAction::Set {
                    address: "/out/level".to_string(),
                    value: Value::Int(7),
                },
                RuleAction::Publish {
                    address: "/out/fired".to_string(),
                    signal: SignalType::Event,
                    value: Some(Value::Bool(true)),
                },
            ],
            cooldown: None,
        }
    }

    /// B gets each of the rule's actions once.
    async fn assert_rule_fired_once(collector: &ValueCollector) {
        assert!(
            collector.wait_for_count(2, DEADLINE).await,
            "B got {:?}",
            collector.values()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut got: Vec<_> = collector
            .values()
            .into_iter()
            .filter(|(address, _)| address.starts_with("/out/"))
            .collect();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![
                ("/out/fired".to_string(), Value::Bool(true)),
                ("/out/level".to_string(), Value::Int(7)),
            ],
            "each action once"
        );
    }

    #[tokio::test]
    async fn an_mqtt_publish_triggers_rules() {
        let cluster = Cluster::start_with(&["A", "B"], Wiring::bus_only(), |id, r| {
            with_rules_on(id, r, &["/mqtt/**"])
        })
        .await;
        let on_a = start_adapters(&cluster.pod("A").router).await;
        let (_sub, collector) = subscribe_on(&cluster, "B", "/out/*").await;

        let (mut stream, mut read) = mqtt_connect(&on_a.mqtt, "sensor").await;
        mqtt_publish(&mut stream, &mut read, "sensors/temp", "21.5").await;

        assert_rule_fired_once(&collector).await;
    }

    #[tokio::test]
    async fn an_osc_message_triggers_rules() {
        let cluster = Cluster::start_with(&["A", "B"], Wiring::bus_only(), |id, r| {
            with_rules_on(id, r, &["/osc/**"])
        })
        .await;
        let on_a = start_adapters(&cluster.pod("A").router).await;
        let (_sub, collector) = subscribe_on(&cluster, "B", "/out/*").await;

        let osc = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let packet = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
            addr: "/fader/1".to_string(),
            args: vec![rosc::OscType::Float(0.25)],
        }))
        .unwrap();
        // UDP to an adapter that may not be bound yet: send until one lands.
        let landed = wait_for(
            || async {
                if cluster
                    .pod("A")
                    .router
                    .state()
                    .get("/osc/fader/1")
                    .is_some()
                {
                    return true;
                }
                osc.send_to(&packet, &on_a.osc).await.unwrap();
                false
            },
            Duration::from_millis(100),
            DEADLINE,
        )
        .await;
        assert!(landed, "the OSC message never arrived");

        assert_rule_fired_once(&collector).await;
    }

    #[tokio::test]
    async fn the_actions_of_a_rule_reach_subscribers_on_another_pod() {
        let cluster = Cluster::start_with(&["A", "B"], Wiring::bus_only(), with_rule).await;
        let (_sub, collector) = subscribe_on(&cluster, "B", "/out/*").await;

        let writer = Clasp::connect_to(&cluster.pod("A").url()).await.unwrap();
        writer.set("/in/x", 1).await.unwrap();

        assert!(
            collector.wait_for_count(2, DEADLINE).await,
            "B got {:?}",
            collector.values()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut got = collector.values();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![
                ("/out/fired".to_string(), Value::Bool(true)),
                ("/out/level".to_string(), Value::Int(7)),
            ],
            "each action once"
        );
    }
}
