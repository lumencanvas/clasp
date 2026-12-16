//! Strict params written through MQTT, OSC and rules: decided in the param
//! buckets as a CLASP SET is, so another pod's lock keeps them out too.
//!
//! Ignored by default; they need a NATS server with JetStream, 2.11 or
//! later. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 cargo test -p clasp-router \
//!     --features nats,full,rules --test param_kv_strict_adapter_tests -- --ignored
//! ```

#![cfg(all(feature = "nats", feature = "mqtt-server", feature = "osc-server"))]

#[path = "support/adapters.rs"]
mod adapters;
#[path = "param_kv/cluster.rs"]
mod cluster;
#[path = "support/raw_set.rs"]
mod raw_set;

use adapters::{mqtt_connect, mqtt_publish, start_adapters, Adapters};
use clasp_core::address::Pattern;
use clasp_core::{Message, SetMessage, Value};
use clasp_router::{Router, RouterStateConfig};
use clasp_test_utils::{wait_for, TestRouter};
use cluster::{Cluster, WAIT};
use raw_set::RawSession;
use std::sync::Arc;
use std::time::Duration;

/// Long enough for a write that was wrongly let through to show.
const SETTLE: Duration = Duration::from_millis(300);

const STRICT: [&str; 3] = ["/mqtt/**", "/osc/**", "/out/**"];

/// A pod whose MQTT, OSC and rule outputs are strict, with the adapters
/// served; `rules` are its rules.
async fn pod(cluster: &Cluster, name: &str, rules: Option<RulesEngine>) -> Pod {
    let strict = STRICT
        .iter()
        .map(|p| Pattern::compile(p).unwrap())
        .collect();
    let router = cluster
        .builder(name, RouterStateConfig::default())
        .await
        .with_strict_params(strict);
    let router = Arc::new(with_rules(router, rules));
    let adapters = start_adapters(&router).await;
    let served = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
    Pod {
        router,
        served,
        adapters,
    }
}

struct Pod {
    router: Arc<Router>,
    served: TestRouter,
    adapters: Adapters,
}

#[cfg(feature = "rules")]
type RulesEngine = clasp_rules::RulesEngine;
#[cfg(not(feature = "rules"))]
type RulesEngine = ();

#[cfg(feature = "rules")]
fn with_rules(router: Router, rules: Option<RulesEngine>) -> Router {
    match rules {
        Some(engine) => router.with_rules(engine),
        None => router,
    }
}

#[cfg(not(feature = "rules"))]
fn with_rules(router: Router, _: Option<RulesEngine>) -> Router {
    router
}

fn locking(address: &str, value: i64) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock: true,
        unlock: false,
        ttl: None,
    })
}

/// The value the buckets hold for `address`, once they hold one.
async fn stored(cluster: &Cluster, address: &str) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Ok(Some(stored)) = cluster.kv.get(address).await {
            if let Ok((Message::Set(set), _)) = clasp_core::codec::decode(&stored.frame) {
                return Some(set.value);
            }
        }
        if tokio::time::Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// An MQTT PUBLISH to a strict address is stored in the buckets, and one to
/// a param locked through another pod is not applied anywhere.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn an_mqtt_publish_to_a_strict_param_is_decided_in_the_buckets() {
    let cluster = Cluster::new().await;
    let a = pod(&cluster, "pod-a", None).await;
    let b = pod(&cluster, "pod-b", None).await;
    let mut holder = RawSession::open(&b.served.url()).await;
    holder.set(&locking("/mqtt/held", 1)).await.unwrap();

    let (mut stream, mut read) = mqtt_connect(&a.adapters.mqtt, "sensor").await;
    mqtt_publish(&mut stream, &mut read, "free", "5").await;
    mqtt_publish(&mut stream, &mut read, "held", "2").await;

    assert!(stored(&cluster, "/mqtt/free").await.is_some(), "stored");
    tokio::time::sleep(SETTLE).await;
    assert_eq!(stored(&cluster, "/mqtt/held").await, Some(Value::Int(1)));
    for pod in [&a, &b] {
        assert_ne!(pod.router.state().get("/mqtt/held"), Some(Value::Int(2)));
    }
    holder.close().await;
    cluster.remove().await;
}

/// The same for an OSC message.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn an_osc_message_to_a_strict_param_is_decided_in_the_buckets() {
    let cluster = Cluster::new().await;
    let a = pod(&cluster, "pod-a", None).await;
    let b = pod(&cluster, "pod-b", None).await;
    let mut holder = RawSession::open(&b.served.url()).await;
    holder.set(&locking("/osc/held", 1)).await.unwrap();

    let osc = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let packet = |addr: &str| {
        rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
            addr: addr.to_string(),
            args: vec![rosc::OscType::Int(2)],
        }))
        .unwrap()
    };
    // UDP to an adapter that may not be bound yet: send until one lands.
    let landed = wait_for(
        || async {
            osc.send_to(&packet("/free"), &a.adapters.osc)
                .await
                .unwrap();
            matches!(cluster.kv.get("/osc/free").await, Ok(Some(_)))
        },
        Duration::from_millis(100),
        WAIT,
    )
    .await;
    assert!(landed, "an OSC write to a free strict param is stored");

    osc.send_to(&packet("/held"), &a.adapters.osc)
        .await
        .unwrap();
    tokio::time::sleep(SETTLE).await;
    assert_eq!(stored(&cluster, "/osc/held").await, Some(Value::Int(1)));
    for pod in [&a, &b] {
        assert_ne!(pod.router.state().get("/osc/held"), Some(Value::Int(2)));
    }
    holder.close().await;
    cluster.remove().await;
}

/// A rule's SET to a strict address, triggered by a write, is decided in
/// the buckets too.
#[cfg(feature = "rules")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_rules_set_to_a_strict_param_is_decided_in_the_buckets() {
    use clasp_rules::{Rule, RuleAction, Trigger};
    let rule = |trigger: &str, target: &str| Rule {
        id: format!("{trigger} sets {target}"),
        name: "set it".to_string(),
        enabled: true,
        trigger: Trigger::OnChange {
            pattern: trigger.to_string(),
        },
        conditions: vec![],
        actions: vec![RuleAction::Set {
            address: target.to_string(),
            value: Value::Int(7),
        }],
        cooldown: None,
    };
    let mut engine = RulesEngine::new();
    engine.add_rule(rule("/in/free", "/out/free")).unwrap();
    engine.add_rule(rule("/in/held", "/out/held")).unwrap();
    let cluster = Cluster::new().await;
    let a = pod(&cluster, "pod-a", Some(engine)).await;
    let b = pod(&cluster, "pod-b", None).await;
    let mut holder = RawSession::open(&b.served.url()).await;
    holder.set(&locking("/out/held", 1)).await.unwrap();

    let writer = a.served.connect_client().await.unwrap();
    writer.set("/in/free", 1).await.unwrap();
    writer.set("/in/held", 1).await.unwrap();

    assert_eq!(stored(&cluster, "/out/free").await, Some(Value::Int(7)));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(stored(&cluster, "/out/held").await, Some(Value::Int(1)));
    for pod in [&a, &b] {
        assert_ne!(pod.router.state().get("/out/held"), Some(Value::Int(7)));
    }
    holder.close().await;
    cluster.remove().await;
}
