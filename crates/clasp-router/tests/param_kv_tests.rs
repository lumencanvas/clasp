//! Routers keeping a cluster's params in NATS JetStream key-value buckets.
//!
//! Ignored by default; they need a NATS server with JetStream, 2.11 or
//! later. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test param_kv_tests -- --ignored
//! ```
//!
//! Every pod runs with bus state requests off, so a value can only come
//! from the bus or the buckets.

#![cfg(feature = "nats")]

#[path = "param_kv/cluster.rs"]
mod cluster;

use clasp_bus::KvValue;
use clasp_core::state::StateStoreConfig;
use clasp_core::{codec, Message, SetMessage, Ttl, Value};
use clasp_router::RouterStateConfig;
use clasp_test_utils::{TestRouter, ValueCollector};
use cluster::{client, Cluster, WAIT};
use std::sync::Arc;
use std::time::Duration;

/// A value set where no other pod had interest reaches a client that
/// subscribes on another pod later, from the buckets.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_late_subscriber_on_another_pod_gets_the_value_from_the_buckets() {
    let cluster = Cluster::new().await;
    let a = cluster.pod("pod-a").await;
    let b = cluster.pod("pod-b").await;
    let x = cluster.addr("x");

    let writer = client(&a).await;
    writer.set(&x, Value::Int(7)).await.unwrap();
    assert!(cluster.stored(&x, Value::Int(7)).await, "written back");

    let reader = client(&b).await;
    let got = ValueCollector::new();
    reader
        .subscribe(&cluster.addr("**"), got.callback_ref())
        .await
        .unwrap();
    assert!(
        got.wait_for_count(1, WAIT).await,
        "the late subscriber on pod B must get the value set on pod A"
    );
    assert_eq!(got.values()[0], (x.clone(), Value::Int(7)));
    cluster.remove().await;
}

/// A GET on a pod with no interest in the address answers the newest
/// value, each time, though the bus never brought it there.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_get_on_a_pod_without_interest_reads_the_newest_value() {
    let cluster = Cluster::new().await;
    let a = cluster.pod("pod-a").await;
    let b = cluster.pod("pod-b").await;
    let x = cluster.addr("x");
    let writer = client(&a).await;
    let reader = client(&b).await;

    for n in 1..=3 {
        writer.set(&x, Value::Int(n)).await.unwrap();
        assert!(cluster.stored(&x, Value::Int(n)).await);
        assert_eq!(reader.get(&x).await.unwrap(), Value::Int(n));
    }
    cluster.remove().await;
}

/// A value outlives the pod that wrote it: a pod started afterwards
/// answers it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_value_outlives_the_pod_that_wrote_it() {
    let cluster = Cluster::new().await;
    let x = cluster.addr("kept");
    {
        let a = cluster.pod("pod-a").await;
        let writer = client(&a).await;
        writer.set(&x, Value::Float(0.5)).await.unwrap();
        assert!(cluster.stored(&x, Value::Float(0.5)).await);
        writer.close().await;
        drop(a);
    }
    let c = cluster.pod("pod-c").await;
    let reader = client(&c).await;
    assert_eq!(reader.get(&x).await.unwrap(), Value::Float(0.5));
    cluster.remove().await;
}

/// Another pod set a value just before this pod subscribed (so the live
/// SET never reached this pod) and wrote it to the buckets just after this
/// pod's first scan: the second scan a moment later still brings it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_value_flushed_just_after_the_first_scan_still_arrives() {
    let cluster = Cluster::new().await;
    let b = cluster.pod("pod-b").await;
    let reader = client(&b).await;
    let got = ValueCollector::new();
    reader
        .subscribe(&cluster.addr("**"), got.callback_ref())
        .await
        .unwrap();
    // Pod B's first scan has run and found nothing.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(got.count(), 0);

    // What pod A's write-back stores.
    let x = cluster.addr("x");
    let revision = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    let frame = codec::encode(&Message::Set(SetMessage {
        address: x.clone(),
        value: Value::Int(5),
        revision: Some(revision),
        lock: false,
        unlock: false,
        ttl: None,
    }))
    .unwrap();
    let value = KvValue {
        revision,
        origin: format!("pod-a-{}", cluster.tag),
        frame,
        lock: None,
    };
    cluster.kv.put_if_newer(&x, &value, None).await.unwrap();

    assert!(
        got.wait_for_count(1, WAIT).await,
        "the value written to the buckets after the first scan reaches the subscriber"
    );
    assert_eq!(got.values()[0], (x, Value::Int(5)));
    cluster.remove().await;
}

/// A param set without a TTL goes to the buckets with the router's param
/// TTL, so the NATS server removes it as the pods do.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn the_routers_param_ttl_applies_in_the_buckets() {
    let cluster = Cluster::new().await;
    let state_config = RouterStateConfig {
        param_config: StateStoreConfig {
            param_ttl: Some(Duration::from_secs(1)),
            ..StateStoreConfig::default()
        },
        ..RouterStateConfig::default()
    };
    let a = cluster.pod_with("pod-a", state_config).await;
    let x = cluster.addr("x");
    let writer = client(&a).await;
    writer.set(&x, Value::Int(1)).await.unwrap();
    assert!(cluster.stored(&x, Value::Int(1)).await);
    assert!(
        cluster.expired(&x).await,
        "gone from the buckets after the param TTL"
    );
    cluster.remove().await;
}

/// A SET without a TTL keeps the TTL an earlier SET gave the param, in the
/// buckets as on the pod.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_ttl_an_earlier_set_gave_carries_to_the_buckets() {
    let cluster = Cluster::new().await;
    let a = cluster
        .pod_with("pod-a", RouterStateConfig::unlimited())
        .await;
    let y = cluster.addr("y");
    let writer = client(&a).await;
    writer
        .set_with_ttl(&y, Value::Int(1), Ttl::Absolute(1))
        .await
        .unwrap();
    writer.set(&y, Value::Int(2)).await.unwrap();
    assert!(cluster.stored(&y, Value::Int(2)).await);
    assert!(
        cluster.expired(&y).await,
        "the second value keeps the first one's TTL"
    );
    cluster.remove().await;
}

/// A router stopped and served again writes back through its new run: the
/// write-back of the first run ended with it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_router_served_again_still_writes_back() {
    let cluster = Cluster::new().await;
    let router = cluster.router("pod-a", RouterStateConfig::default()).await;
    let x = cluster.addr("x");
    {
        let first = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
        let writer = client(&first).await;
        writer.set(&x, Value::Int(1)).await.unwrap();
        assert!(cluster.stored(&x, Value::Int(1)).await);
        writer.close().await;
    }
    router.stop();
    assert!(router.wait_stopped(Duration::from_secs(5)).await);

    let second = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
    let writer = client(&second).await;
    writer.set(&x, Value::Int(2)).await.unwrap();
    assert!(
        cluster.stored(&x, Value::Int(2)).await,
        "the second run's writes reach the buckets"
    );
    cluster.remove().await;
}
