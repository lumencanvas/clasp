//! A pod's consumer of a shared event log reads only the namespaces its
//! subscriptions need, and restarts on a new set without losing or
//! repeating an event.
//!
//! Ignored by default; they need a NATS server with JetStream. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test -p clasp-router --features nats --test shared_event_log_filter_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

#[path = "support/shared_log.rs"]
mod shared_log;

use clasp_bus::async_nats::{self, jetstream};
use clasp_bus::JetStreamLogConfig;
use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::{wait_for, ValueCollector};
use futures::StreamExt;
use shared_log::{delete_stream, log_config, nats_url, Pod, WAIT};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The filter subjects of each consumer on the stream, sorted.
async fn filters(config: &JetStreamLogConfig) -> Vec<Vec<String>> {
    let client = async_nats::connect(nats_url()).await.unwrap();
    let Ok(stream) = jetstream::new(client).get_stream(&config.stream).await else {
        return Vec::new();
    };
    let mut all = Vec::new();
    let mut consumers = stream.consumers();
    while let Some(Ok(info)) = consumers.next().await {
        let mut subjects = info.config.filter_subjects.clone();
        if !info.config.filter_subject.is_empty() {
            subjects.push(info.config.filter_subject.clone());
        }
        subjects.sort();
        all.push(subjects);
    }
    all.sort();
    all
}

/// Wait until the stream's one consumer reads exactly `names`, or every
/// namespace for `["*"]`.
async fn reads(config: &JetStreamLogConfig, names: &[&str]) -> bool {
    let root = &config.subject_root;
    let mut want: Vec<String> = if names == ["*"] {
        vec![format!("{root}.>")]
    } else {
        names
            .iter()
            .flat_map(|n| [format!("{root}.{n}"), format!("{root}.{n}.>")])
            .collect()
    };
    want.sort();
    let want = vec![want];
    let want = &want;
    wait_for(
        || async move { &filters(config).await == want },
        Duration::from_millis(20),
        WAIT,
    )
    .await
}

/// A round trip on `client`'s connection: the router has answered every
/// message the client sent before it, a SUBSCRIBE included. Each call uses
/// an address of its own: a GET is answered by any SNAPSHOT that holds its
/// address, such as the one sent after WELCOME, so a GET of an address
/// that had a value before can come back with that value.
async fn synced(client: &Clasp) {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let address = format!("/sync/{n}");
    client.set(&address, n as i64).await.unwrap();
    assert_eq!(client.get(&address).await.unwrap(), Value::Int(n as i64));
}

fn ints(collector: &ValueCollector) -> Vec<i64> {
    collector
        .values()
        .into_iter()
        .filter_map(|(_, v)| match v {
            Value::Int(n) => Some(n),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_pod_reads_only_the_namespaces_its_subscriptions_need() {
    let config = log_config();
    let pod = Pod::start_logging("filter", &config, "/**").await;
    let client = pod.client().await;
    let sink = ValueCollector::new();

    let one = client
        .subscribe("/ns1/**", sink.callback_ref())
        .await
        .unwrap();
    assert!(reads(&config, &["ns1"]).await, "ns1");
    client
        .subscribe("/ns2/x", sink.callback_ref())
        .await
        .unwrap();
    assert!(reads(&config, &["ns1", "ns2"]).await, "ns1 and ns2");
    client.unsubscribe(one).await.unwrap();
    client
        .subscribe("/ns3/*", sink.callback_ref())
        .await
        .unwrap();
    assert!(
        reads(&config, &["ns2", "ns3"]).await,
        "the next restart drops ns1"
    );
    client.subscribe("/*/x", sink.callback_ref()).await.unwrap();
    assert!(
        reads(&config, &["*"]).await,
        "a wildcard namespace reads all"
    );

    client.close().await;
    delete_stream(&config).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_pod_reads_only_namespaces_the_log_covers() {
    let config = log_config();
    let pod = Pod::start_logging("covers", &config, "/chat/**").await;
    let client = pod.client().await;
    let sink = ValueCollector::new();

    client
        .subscribe("/lights/**", sink.callback_ref())
        .await
        .unwrap();
    synced(&client).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(filters(&config).await.is_empty(), "no consumer for lights");
    client.subscribe("/**", sink.callback_ref()).await.unwrap();
    assert!(reads(&config, &["chat"]).await, "all of what is logged");

    client.close().await;
    delete_stream(&config).await;
}

/// Once a SUBSCRIBE in a namespace the pod did not read is answered, the
/// next event published there reaches it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_subscription_in_a_new_namespace_gets_the_next_event() {
    let config = log_config();
    let a = Pod::start_logging("next-a", &config, "/**").await;
    let b = Pod::start_logging("next-b", &config, "/**").await;
    let reader = a.client().await;
    let writer = b.client().await;
    let got = ValueCollector::new();

    for n in 0..20 {
        reader
            .subscribe(&format!("/n{n}/**"), got.callback_ref())
            .await
            .unwrap();
        synced(&reader).await;
        writer
            .emit(&format!("/n{n}/x"), Value::Int(n))
            .await
            .unwrap();
    }
    assert!(got.wait_for_count(20, WAIT).await, "got {:?}", ints(&got));

    reader.close().await;
    writer.close().await;
    delete_stream(&config).await;
}

/// A subscriber keeps getting every event, once and in order, while the
/// consumer restarts again and again for other subscriptions.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn events_stay_whole_and_in_order_while_the_consumer_restarts() {
    let config = log_config();
    let a = Pod::start_logging("restart-a", &config, "/**").await;
    let b = Pod::start_logging("restart-b", &config, "/**").await;
    let listener = a.client().await;
    let got = ValueCollector::new();
    listener
        .subscribe("/steady/**", got.callback_ref())
        .await
        .unwrap();
    synced(&listener).await;

    const COUNT: i64 = 400;
    let writer = b.client().await;
    let writing = tokio::spawn(async move {
        for n in 0..COUNT {
            writer.emit("/steady/x", Value::Int(n)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        writer
    });
    let other = a.client().await;
    let sink = ValueCollector::new();
    for n in 0..20 {
        other
            .subscribe(&format!("/r{n}/**"), sink.callback_ref())
            .await
            .unwrap();
        synced(&other).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let writer = writing.await.unwrap();

    assert!(
        got.wait_for_count(COUNT as u32, WAIT).await,
        "got {} of {COUNT}",
        got.values().len()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ints(&got), (0..COUNT).collect::<Vec<_>>());

    for client in [listener, other, writer] {
        client.close().await;
    }
    delete_stream(&config).await;
}

/// A resumable subscription in a namespace the pod does not read yet,
/// made while events arrive there, gets all of them in order: its replay
/// ends where the restarted consumer starts.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_resumable_subscription_in_a_new_namespace_misses_nothing() {
    let config = log_config();
    let a = Pod::start_logging("resume-a", &config, "/**").await;
    let b = Pod::start_logging("resume-b", &config, "/**").await;

    const COUNT: i64 = 300;
    let writer = b.client().await;
    let writing = tokio::spawn(async move {
        for n in 0..COUNT {
            writer.emit("/fresh/x", Value::Int(n)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        writer
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let reader = a.client().await;
    let got = ValueCollector::new();
    reader
        .subscribe_resumable("/fresh/**", Some(0), got.callback_ref())
        .await
        .unwrap();
    let writer = writing.await.unwrap();

    assert!(
        got.wait_for_count(COUNT as u32, WAIT).await,
        "got {} of {COUNT}",
        got.values().len()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ints(&got), (0..COUNT).collect::<Vec<_>>());
    assert!(reader.last_error().is_none());

    reader.close().await;
    writer.close().await;
    delete_stream(&config).await;
}

/// A resumable subscription from the present, in a namespace the pod did
/// not read, is not given the events logged there before it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_resumable_subscription_from_the_present_skips_older_events() {
    let config = log_config();
    let a = Pod::start_logging("present-a", &config, "/**").await;
    let b = Pod::start_logging("present-b", &config, "/**").await;
    // Pod A reads something, so its position moves with the log.
    let watcher = a.client().await;
    watcher
        .subscribe("/elsewhere/**", ValueCollector::new().callback_ref())
        .await
        .unwrap();
    synced(&watcher).await;

    let writer = b.client().await;
    for n in 0..5 {
        writer.emit("/old/x", Value::Int(n)).await.unwrap();
    }
    assert!(shared_log::logged(&config, 5).await, "five logged");

    let reader = a.client().await;
    let got = ValueCollector::new();
    let id = reader
        .subscribe_resumable("/old/**", None, got.callback_ref())
        .await
        .unwrap();
    synced(&reader).await;
    assert!(shared_log::until(|| reader.cursor(id).is_some()).await);
    writer.emit("/old/x", Value::Int(99)).await.unwrap();

    assert!(got.wait_for_count(1, WAIT).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ints(&got), vec![99]);

    for client in [watcher, writer, reader] {
        client.close().await;
    }
    delete_stream(&config).await;
}
