//! Strict params: a write to a strict address is decided in the param
//! buckets, so a revision check or a lock holds across pods.
//!
//! Ignored by default; they need a NATS server with JetStream, 2.11 or
//! later. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test param_kv_strict_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

#[path = "param_kv/cluster.rs"]
mod cluster;
#[path = "support/raw_set.rs"]
mod raw_set;

use clasp_core::address::Pattern;
use clasp_core::{BundleMessage, Message, SetMessage, Value};
use clasp_router::RouterStateConfig;
use clasp_test_utils::{wait_for, TestRouter, ValueCollector};
use cluster::{client, Cluster, WAIT};
use raw_set::{raw_set, RawSession};
use std::sync::Arc;
use std::time::Duration;

/// A pod whose writes under `strict/**` are strict.
async fn strict_pod(cluster: &Cluster, name: &str) -> TestRouter {
    strict_pod_leasing(cluster, name, Duration::from_secs(30)).await
}

/// [`strict_pod`] with a lock lease of `lease`.
async fn strict_pod_leasing(cluster: &Cluster, name: &str, lease: Duration) -> TestRouter {
    let router = cluster
        .builder(name, RouterStateConfig::default())
        .await
        .with_strict_params(vec![Pattern::compile(&cluster.addr("strict/**")).unwrap()])
        .with_strict_lock_lease(lease);
    TestRouter::start_with_shared_router(Arc::new(router)).await
}

fn set(address: &str, value: i64) -> SetMessage {
    SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    }
}

fn plain(address: &str, value: i64) -> Message {
    Message::Set(set(address, value))
}

fn expecting(address: &str, value: i64, revision: u64) -> Message {
    Message::Set(SetMessage {
        revision: Some(revision),
        ..set(address, value)
    })
}

fn locking(address: &str, value: i64) -> Message {
    Message::Set(SetMessage {
        lock: true,
        ..set(address, value)
    })
}

fn unlocking(address: &str, value: i64) -> Message {
    Message::Set(SetMessage {
        unlock: true,
        ..set(address, value)
    })
}

/// Writers on two pods that expect the same revision at the same moment:
/// exactly one is taken, every time, and it is in the buckets when it is
/// acknowledged.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn two_pods_never_both_pass_the_same_expected_revision() {
    let cluster = Cluster::new().await;
    let a = strict_pod(&cluster, "pod-a").await;
    let b = strict_pod(&cluster, "pod-b").await;
    let x = cluster.addr("strict/x");
    let mut writers = Vec::new();
    for pod in [&a, &b, &a, &b] {
        writers.push(RawSession::open(&pod.url()).await);
    }

    let mut revision = writers[0].set(&plain(&x, 0)).await.unwrap().unwrap();
    for round in 0..100 {
        let sets: Vec<Message> = (0..writers.len() as i64)
            .map(|value| expecting(&x, value, revision))
            .collect();
        let answers = futures::future::join_all(
            writers
                .iter_mut()
                .zip(&sets)
                .map(|(writer, set)| writer.set(set)),
        )
        .await;
        let taken: Vec<u64> = answers
            .iter()
            .filter_map(|answer| answer.ok().flatten())
            .collect();
        assert_eq!(taken.len(), 1, "round {round}: {answers:?}");
        assert_eq!(
            answers.iter().filter(|a| **a == Err(400)).count(),
            answers.len() - 1,
            "round {round}: the others are revision conflicts: {answers:?}"
        );
        revision = taken[0];
        let stored = cluster.kv.get(&x).await.unwrap().expect("stored");
        assert_eq!(stored.revision, revision, "round {round}: in the buckets");
    }
    for writer in writers {
        writer.close().await;
    }
    cluster.remove().await;
}

/// A lock taken through one pod keeps writers on another out, and its
/// holder in.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_lock_taken_on_one_pod_keeps_writers_on_another_out() {
    let cluster = Cluster::new().await;
    let a = strict_pod(&cluster, "pod-a").await;
    let b = strict_pod(&cluster, "pod-b").await;
    let x = cluster.addr("strict/x");
    let mut holder = RawSession::open(&a.url()).await;
    let mut other = RawSession::open(&b.url()).await;

    holder.set(&locking(&x, 1)).await.unwrap();
    assert_eq!(other.set(&plain(&x, 2)).await, Err(401));
    assert_eq!(other.set(&unlocking(&x, 2)).await, Err(401));
    assert_eq!(other.set(&locking(&x, 2)).await, Err(401));
    holder.set(&plain(&x, 3)).await.unwrap();
    let stored = cluster.kv.get(&x).await.unwrap().expect("stored");
    assert!(stored.lock.is_some(), "the lock is in the buckets");

    holder.set(&unlocking(&x, 4)).await.unwrap();
    assert!(other.set(&plain(&x, 5)).await.is_ok(), "unlocked");
    holder.close().await;
    other.close().await;
    cluster.remove().await;
}

/// The SETs of a bundle are strict too, and apply in order.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_bundles_strict_sets_are_decided_in_the_buckets() {
    let cluster = Cluster::new().await;
    let a = strict_pod(&cluster, "pod-a").await;
    let b = strict_pod(&cluster, "pod-b").await;
    let x = cluster.addr("strict/x");
    let y = cluster.addr("strict/y");
    let mut holder = RawSession::open(&a.url()).await;
    let mut other = RawSession::open(&b.url()).await;

    let bundle = Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![locking(&x, 1), plain(&x, 2), plain(&y, 3)],
    });
    holder.set(&bundle).await.unwrap();
    assert_eq!(other.set(&plain(&x, 4)).await, Err(401));
    assert!(other.set(&plain(&y, 5)).await.is_ok());
    assert!(cluster.stored(&x, Value::Int(2)).await, "in order");
    holder.close().await;
    other.close().await;
    cluster.remove().await;
}

/// A strict write reaches subscribers on its own pod and on others, as any
/// write does, and a plain client writes strict params as it writes others.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_strict_write_reaches_subscribers_on_every_pod() {
    let cluster = Cluster::new().await;
    let a = strict_pod(&cluster, "pod-a").await;
    let b = strict_pod(&cluster, "pod-b").await;
    let x = cluster.addr("strict/x");
    let near = ValueCollector::new();
    let far = ValueCollector::new();
    let on_a = client(&a).await;
    let on_b = client(&b).await;
    on_a.subscribe(&x, near.callback_ref()).await.unwrap();
    on_b.subscribe(&x, far.callback_ref()).await.unwrap();

    on_a.set(&x, 7).await.unwrap();
    assert!(near.wait_for_count(1, WAIT).await, "own pod");
    assert!(far.wait_for_count(1, WAIT).await, "other pod");
    assert_eq!(near.values()[0].1, Value::Int(7));
    assert_eq!(far.values()[0].1, Value::Int(7));
    cluster.remove().await;
}

/// A strict lock ends with its holder's session, for writers on every pod.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_strict_lock_ends_with_its_session() {
    let cluster = Cluster::new().await;
    let a = strict_pod(&cluster, "pod-a").await;
    let b = strict_pod(&cluster, "pod-b").await;
    let x = cluster.addr("strict/x");
    let mut holder = RawSession::open(&a.url()).await;
    holder.set(&locking(&x, 1)).await.unwrap();
    assert_eq!(raw_set(&b.url(), &plain(&x, 2)).await, Err(401));

    holder.close().await;
    let freed = wait_for(
        || async { raw_set(&b.url(), &plain(&x, 3)).await.is_ok() },
        Duration::from_millis(50),
        Duration::from_secs(5),
    )
    .await;
    assert!(freed, "the lock outlived its session");
    let stored = cluster.kv.get(&x).await.unwrap().expect("stored");
    assert_eq!(stored.lock, None);
    cluster.remove().await;
}

/// The holder's pod renews its lock, so the lock outlasts its lease while
/// the holder stays connected.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_strict_lock_is_renewed_while_its_holder_stays() {
    let lease = Duration::from_millis(600);
    let cluster = Cluster::new().await;
    let a = strict_pod_leasing(&cluster, "pod-a", lease).await;
    let b = strict_pod_leasing(&cluster, "pod-b", lease).await;
    let x = cluster.addr("strict/x");
    let mut holder = RawSession::open(&a.url()).await;
    holder.set(&locking(&x, 1)).await.unwrap();

    tokio::time::sleep(lease * 3).await;
    assert_eq!(
        raw_set(&b.url(), &plain(&x, 2)).await,
        Err(401),
        "the lock lapsed while its holder stayed"
    );
    holder.close().await;
    cluster.remove().await;
}
