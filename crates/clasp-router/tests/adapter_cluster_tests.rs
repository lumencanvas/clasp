//! MQTT, OSC and rule-engine traffic across pods.
//!
//! A message entering through the MQTT or OSC adapter, and the SETs and
//! PUBLISHes of a rule a write triggered, reach other pods as a CLASP SET
//! does. MQTT subscriptions and OSC auto-subscriptions register bus interest,
//! so writes on other pods reach those clients too.

#![cfg(all(feature = "mqtt-server", feature = "osc-server"))]

#[path = "support/adapters.rs"]
mod adapters;
mod common;

use std::time::Duration;

use adapters::*;
use clasp_client::Clasp;
use clasp_core::Value;
use clasp_router::Router;
use clasp_test_utils::{wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use common::{Cluster, Wiring};
use mqttbytes::v4::Unsubscribe;
use tokio::net::UdpSocket;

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
