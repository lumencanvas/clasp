//! Late-joiner state between pods.
//!
//! The bus carries a write only to the pods that had interest when it was
//! made. When a pod starts to need a subject, it asks the other pods for the
//! values under it, so a client subscribing there late still gets them.

mod common;

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::{wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use common::{Cluster, Wiring};

const DEADLINE: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(300);

/// Write `values` through a client on `pod` and wait until that pod holds
/// every one of them.
async fn write_on(cluster: &Cluster, pod: &str, values: &[(&str, i64)]) -> Clasp {
    let writer = Clasp::connect_to(&cluster.pod(pod).url()).await.unwrap();
    for (address, value) in values {
        writer.set(address, *value).await.unwrap();
    }
    let reader = Clasp::connect_to(&cluster.pod(pod).url()).await.unwrap();
    for (address, value) in values {
        let held = wait_for(
            || async {
                reader.get_optional(address).await.ok().flatten() == Some(Value::Int(*value))
            },
            DEFAULT_CHECK_INTERVAL,
            DEADLINE,
        )
        .await;
        assert!(held, "pod {pod} never held {address}");
    }
    reader.close().await;
    writer
}

async fn subscribe_on(cluster: &Cluster, pod: &str, pattern: &str) -> (Clasp, ValueCollector) {
    let client = Clasp::connect_to(&cluster.pod(pod).url()).await.unwrap();
    let collector = ValueCollector::new();
    client
        .subscribe(pattern, collector.callback_ref())
        .await
        .unwrap();
    (client, collector)
}

fn requests_to(cluster: &Cluster, pod: &str) -> usize {
    cluster
        .broker
        .state_sync_forwarded()
        .iter()
        .filter(|(to, subject)| to == pod && clasp_bus::is_state_request_subject(subject))
        .count()
}

#[tokio::test]
async fn a_late_subscriber_on_another_pod_gets_values_written_before_it_had_interest() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let _writer = write_on(
        &cluster,
        "A",
        &[("/room/a", 1), ("/room/b", 2), ("/lights/1", 3)],
    )
    .await;

    let (late, collector) = subscribe_on(&cluster, "B", "/room/*").await;
    assert!(
        collector.wait_for_count(2, DEADLINE).await,
        "the late subscriber on B got {:?}",
        collector.values()
    );
    tokio::time::sleep(SETTLE).await;
    let mut got = collector.values();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            ("/room/a".to_string(), Value::Int(1)),
            ("/room/b".to_string(), Value::Int(2)),
        ],
        "each value once, nothing outside the pattern"
    );
    // B now holds them, so a GET there answers too.
    assert_eq!(
        late.get_optional("/room/b").await.unwrap(),
        Some(Value::Int(2))
    );
    assert_eq!(requests_to(&cluster, "A"), 1);
}

#[tokio::test]
async fn with_state_sync_off_a_late_subscriber_gets_nothing_from_other_pods() {
    let wiring = Wiring {
        state_sync: false,
        ..Wiring::bus_only()
    };
    let cluster = Cluster::start(&["A", "B"], wiring).await;
    let _writer = write_on(&cluster, "A", &[("/room/a", 1)]).await;

    let (_late, collector) = subscribe_on(&cluster, "B", "/room/*").await;
    tokio::time::sleep(SETTLE * 2).await;
    assert_eq!(collector.count(), 0, "{:?}", collector.values());
    assert!(cluster.broker.state_sync_interests("B").is_empty());
    assert!(cluster.broker.state_sync_forwarded().is_empty());
}

/// A value the pod already holds at the same revision changes nothing and is
/// delivered to nobody: the first subscriber, which got it live, does not get
/// it again when a second subscription makes the pod ask once more.
#[tokio::test]
async fn a_value_the_pod_already_holds_is_not_delivered_again() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let (_first, first) = subscribe_on(&cluster, "B", "/room/**").await;
    let ready = wait_for(
        || async { cluster.broker.interest_count("B") > 0 },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(ready);
    let _writer = write_on(&cluster, "A", &[("/room/a", 1)]).await;
    assert!(first.wait_for_count(1, DEADLINE).await);

    // A narrower pattern maps to a subject B does not hold yet, so B asks A
    // again and A answers with the same value.
    let (_second, second) = subscribe_on(&cluster, "B", "/room/a").await;
    let asked = wait_for(
        || async { requests_to(&cluster, "A") == 2 },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(asked, "B asked A {} time(s)", requests_to(&cluster, "A"));
    // The second subscriber has it from its snapshot. (A client that
    // subscribes right after connecting can also be handed it from the full
    // snapshot that follows WELCOME, so its count is not asserted.)
    assert!(second.wait_for_count(1, DEADLINE).await);
    assert!(second
        .values()
        .iter()
        .all(|v| v == &("/room/a".to_string(), Value::Int(1))));
    tokio::time::sleep(SETTLE).await;
    assert_eq!(first.values(), vec![("/room/a".to_string(), Value::Int(1))]);
}

/// A pattern with `**` in the middle subscribes a wider subject, and the
/// request asks for everything under it. The subscriber still gets only what
/// its pattern matches.
#[tokio::test]
async fn a_reply_for_a_wider_subject_reaches_only_matching_subscribers() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let _writer = write_on(&cluster, "A", &[("/a/x/z", 1), ("/a/y", 2)]).await;

    let (late, collector) = subscribe_on(&cluster, "B", "/a/**/z").await;
    assert!(collector.wait_for_count(1, DEADLINE).await);
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        collector.values(),
        vec![("/a/x/z".to_string(), Value::Int(1))]
    );
    // The other value came along and is held, though nobody was given it.
    assert_eq!(
        late.get_optional("/a/y").await.unwrap(),
        Some(Value::Int(2))
    );
}

/// Subscribing and unsubscribing in a loop costs one request per interval,
/// and a value written while the pod had no interest still arrives, from the
/// request that was put off.
#[tokio::test]
async fn resubscribing_in_a_loop_is_paced_and_misses_nothing() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    let writer = write_on(&cluster, "A", &[("/room/a", 1)]).await;

    let client = Clasp::connect_to(&cluster.pod("B").url()).await.unwrap();
    let collector = ValueCollector::new();
    for _ in 0..5 {
        let id = client
            .subscribe("/room/*", collector.callback_ref())
            .await
            .unwrap();
        let held = wait_for(
            || async { cluster.broker.interest_count("B") > 0 },
            DEFAULT_CHECK_INTERVAL,
            DEADLINE,
        )
        .await;
        assert!(held);
        client.unsubscribe(id).await.unwrap();
        let released = wait_for(
            || async { cluster.broker.interest_count("B") == 0 },
            DEFAULT_CHECK_INTERVAL,
            DEADLINE,
        )
        .await;
        assert!(released);
    }
    // Written while B has no interest: the bus does not carry it to B.
    writer.set("/room/b", 2).await.unwrap();
    tokio::time::sleep(SETTLE).await;
    let late = ValueCollector::new();
    client
        .subscribe("/room/*", late.callback_ref())
        .await
        .unwrap();

    let arrived = wait_for(
        || async { late.has_address("/room/b") },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(arrived, "the late subscriber got {:?}", late.values());
    // Six subscribes in well under a few intervals: far fewer requests.
    let requests = requests_to(&cluster, "A");
    assert!(
        (2..=4).contains(&requests),
        "{requests} requests for six subscribes"
    );
}

/// Every pod that holds a value answers, each with the pod that minted it as
/// the origin, so the late joiner applies the value once whichever reply
/// comes first.
#[tokio::test]
async fn replies_from_several_pods_deliver_each_value_once() {
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::bus_only()).await;
    // C holds A's value because it was subscribed when A wrote it.
    let (_on_c, on_c) = subscribe_on(&cluster, "C", "/room/*").await;
    let ready = wait_for(
        || async { cluster.broker.interest_count("C") > 0 },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(ready);
    let _writer = write_on(&cluster, "A", &[("/room/a", 1)]).await;
    assert!(on_c.wait_for_count(1, DEADLINE).await);

    let (_late, late) = subscribe_on(&cluster, "B", "/room/*").await;
    let answered = wait_for(
        || async {
            cluster
                .broker
                .state_sync_forwarded()
                .iter()
                .filter(|(to, subject)| to == "B" && clasp_bus::is_state_reply_subject(subject))
                .count()
                == 2
        },
        DEFAULT_CHECK_INTERVAL,
        DEADLINE,
    )
    .await;
    assert!(answered, "both A and C answer");
    tokio::time::sleep(SETTLE).await;
    assert_eq!(late.values(), vec![("/room/a".to_string(), Value::Int(1))]);
}
