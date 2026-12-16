//! A pod with the param buckets drops from memory the params no subscriber
//! there needs, and reads them back when one is needed.
//!
//! Ignored by default; they need a NATS server with JetStream, 2.11 or
//! later. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test param_kv_cache_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

#[path = "param_kv/cluster.rs"]
mod cluster;

use clasp_core::{codec, HelloMessage, Message, SetMessage, Value};
use clasp_router::{Router, RouterStateConfig};
use clasp_test_utils::{wait_for, TestRouter, ValueCollector};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use cluster::{client, Cluster, WAIT};
use std::sync::Arc;
use std::time::Duration;

/// Short, so a test sees a sweep within a second.
const KEEP: Duration = Duration::from_millis(300);

/// Longer than a param is kept past its last use, with a sweep after.
const PAST_KEEP: Duration = Duration::from_millis(1500);

/// A pod whose router the test can look into.
async fn pod(cluster: &Cluster, name: &str, keep: Option<Duration>) -> (TestRouter, Arc<Router>) {
    let router = Arc::new(
        cluster
            .builder(name, RouterStateConfig::default())
            .await
            .with_param_cache_keep(keep),
    );
    let pod = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
    (pod, router)
}

/// Wait until `router` no longer holds `address`.
async fn dropped(router: &Router, address: &str) -> bool {
    wait_for(
        || async { router.state().get(address).is_none() },
        Duration::from_millis(50),
        WAIT,
    )
    .await
}

fn conditional_set(address: &str, value: i64, revision: u64) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: Some(revision),
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// Send `set` on a bare connection, since the client has no SET with an
/// expected revision: `Ok` when it is acknowledged, the error code when it
/// is refused.
async fn raw_set(pod: &TestRouter, set: &Message) -> Result<(), u16> {
    let (sender, mut receiver) = WebSocketTransport::connect(&pod.url())
        .await
        .expect("connect");
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec![],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let answer = tokio::time::timeout(WAIT, async {
        loop {
            let data = match receiver.recv().await {
                Some(TransportEvent::Data(data)) => data,
                Some(_) => continue,
                None => panic!("connection closed"),
            };
            match codec::decode(&data) {
                Ok((Message::Welcome(_), _)) => {
                    sender.send(codec::encode(set).unwrap()).await.unwrap();
                }
                Ok((Message::Ack(_), _)) => break Ok(()),
                Ok((Message::Error(e), _)) => break Err(e.code),
                _ => {}
            }
        }
    })
    .await
    .expect("no answer to the SET");
    let _ = sender.close().await;
    answer
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_param_no_subscriber_needs_is_dropped_and_read_back() {
    let cluster = Cluster::new().await;
    let (a, router) = pod(&cluster, "pod-a", Some(KEEP)).await;
    let x = cluster.addr("x");
    let writer = client(&a).await;
    writer.set(&x, 7).await.unwrap();
    assert!(cluster.stored(&x, Value::Int(7)).await, "written back");

    assert!(dropped(&router, &x).await, "still held");

    assert_eq!(writer.get(&x).await.unwrap(), Value::Int(7), "GET");
    assert!(dropped(&router, &x).await, "held again after the GET");

    let reader = client(&a).await;
    let got = ValueCollector::new();
    reader.subscribe(&x, got.callback_ref()).await.unwrap();
    assert!(got.wait_for_count(1, WAIT).await, "a later subscriber");
    assert_eq!(got.values()[0].1, Value::Int(7));
    cluster.remove().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_param_under_a_held_subject_or_locked_is_kept() {
    let cluster = Cluster::new().await;
    let (a, router) = pod(&cluster, "pod-a", Some(KEEP)).await;
    let watched = cluster.addr("watched/1");
    let locked = cluster.addr("locked");
    let loose = cluster.addr("loose");
    let writer = client(&a).await;
    let got = ValueCollector::new();
    writer
        .subscribe(&cluster.addr("watched/**"), got.callback_ref())
        .await
        .unwrap();
    writer.set(&watched, 1).await.unwrap();
    writer.set_locked(&locked, 2).await.unwrap();
    writer.set(&loose, 3).await.unwrap();

    assert!(dropped(&router, &loose).await, "the loose param is held");
    tokio::time::sleep(PAST_KEEP).await;
    assert_eq!(router.state().get(&watched), Some(Value::Int(1)));
    assert_eq!(router.state().get(&locked), Some(Value::Int(2)));
    cluster.remove().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn no_keep_time_keeps_every_param() {
    let cluster = Cluster::new().await;
    let (a, router) = pod(&cluster, "pod-a", None).await;
    let x = cluster.addr("x");
    let writer = client(&a).await;
    writer.set(&x, 1).await.unwrap();
    assert!(cluster.stored(&x, Value::Int(1)).await);
    tokio::time::sleep(PAST_KEEP).await;
    assert_eq!(router.state().get(&x), Some(Value::Int(1)));
    cluster.remove().await;
}

/// A conditional SET on a param the pod dropped is checked against the
/// buckets, not passed as the first write of a new param.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_conditional_set_on_a_dropped_param_is_checked_against_the_buckets() {
    let cluster = Cluster::new().await;
    let (a, router_a) = pod(&cluster, "pod-a", Some(KEEP)).await;
    let (b, router_b) = pod(&cluster, "pod-b", Some(KEEP)).await;
    let z = cluster.addr("z");

    let on_a = client(&a).await;
    on_a.set(&z, 1).await.unwrap();
    assert!(cluster.stored(&z, Value::Int(1)).await);
    let first = router_a.state().get_state(&z).unwrap().revision;

    let on_b = client(&b).await;
    on_b.set(&z, 2).await.unwrap();
    assert!(cluster.stored(&z, Value::Int(2)).await);
    let second = router_b.state().get_state(&z).unwrap().revision;
    assert!(dropped(&router_a, &z).await, "pod A still holds it");

    on_a.bundle(vec![conditional_set(&z, 3, first)])
        .await
        .unwrap();
    let refused = wait_for(
        || async { on_a.last_error().is_some_and(|e| e.code == 400) },
        Duration::from_millis(20),
        WAIT,
    )
    .await;
    assert!(refused, "a SET at a stale revision was taken");
    assert_eq!(router_a.state().get(&z), Some(Value::Int(2)));

    on_a.clear_error();
    on_a.bundle(vec![conditional_set(&z, 4, second)])
        .await
        .unwrap();
    assert!(
        cluster.stored(&z, Value::Int(4)).await,
        "the current revision"
    );
    assert!(on_a.last_error().is_none());
    cluster.remove().await;
}

/// A conditional SET on a param the pod holds but no subject of its own
/// covers is checked against the buckets: other pods' writes to it never
/// reach this pod, so its copy may be old.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_conditional_set_on_an_unwatched_param_is_checked_against_the_buckets() {
    let cluster = Cluster::new().await;
    // No sweep: pod A keeps its own copy however old it gets.
    let (a, router_a) = pod(&cluster, "pod-a", None).await;
    let (b, router_b) = pod(&cluster, "pod-b", None).await;
    let z = cluster.addr("z");
    let revision_on_b = || router_b.state().get_state(&z).unwrap().revision;

    let on_a = client(&a).await;
    on_a.set(&z, 1).await.unwrap();
    assert!(cluster.stored(&z, Value::Int(1)).await);
    let first = router_a.state().get_state(&z).unwrap().revision;
    let on_b = client(&b).await;
    on_b.set(&z, 2).await.unwrap();
    assert!(cluster.stored(&z, Value::Int(2)).await);
    assert_eq!(router_a.state().get(&z), Some(Value::Int(1)), "pod A heard");

    let stale = conditional_set(&z, 3, first);
    assert_eq!(
        raw_set(&a, &stale).await,
        Err(400),
        "a SET at an old revision"
    );
    assert_eq!(router_a.state().get(&z), Some(Value::Int(2)));

    // Again with a bundle, past the value pod A now holds.
    let second = revision_on_b();
    on_b.set(&z, 4).await.unwrap();
    assert!(cluster.stored(&z, Value::Int(4)).await);
    on_a.bundle(vec![conditional_set(&z, 5, second)])
        .await
        .unwrap();
    let refused = wait_for(
        || async { on_a.last_error().is_some_and(|e| e.code == 400) },
        Duration::from_millis(20),
        WAIT,
    )
    .await;
    assert!(refused, "a bundled SET at an old revision was taken");

    let current = conditional_set(&z, 6, revision_on_b());
    assert_eq!(raw_set(&a, &current).await, Ok(()), "the current revision");
    assert!(cluster.stored(&z, Value::Int(6)).await);
    cluster.remove().await;
}
