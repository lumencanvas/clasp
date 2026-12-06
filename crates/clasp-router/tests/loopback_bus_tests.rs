//! In-process two-pod cross-pod delivery tests.
//!
//! These prove the router's signal-bus path end to end without a NATS server.
//! Two real WebSocket-served routers are wired together by a test-only
//! `LoopbackBus`: one router's `publish` is delivered into the OTHER router's
//! inbound channel, but ONLY for subjects the peer has registered interest in,
//! once per matching subscription as NATS does, with the receiving bus
//! suppressing the resulting duplicates.
//! That interest filtering is the point: it exercises the router's
//! `BusInterest` refcounting and the CLASP-to-NATS subject mapping. A bus that
//! forwarded everything would pass these tests even if interest tracking were
//! broken, so the loopback honors subject interest the same way NATS would.
//!
//! Topology per test: a client on pod B subscribes a pattern; a client on pod A
//! publishes an Event; the assertion is whether B's subscriber sees it.

mod common;

use std::time::Duration;

use clasp_client::Clasp;
use clasp_test_utils::{wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use common::{Cluster, Wiring};

// ============================================================================
// Harness
// ============================================================================

/// Two pods (A and B) wired together over one `LoopbackBroker`, each served on
/// its own WebSocket port. No presence store is configured, so neither pod
/// subscribes a mailbox and a pod's bus interest is exactly its clients'
/// subscriptions. The `interest_count` readiness probes below depend on that.
type TwoPods = Cluster;

async fn two_pods() -> TwoPods {
    Cluster::start(&["A", "B"], Wiring::bus_only()).await
}

/// Subscribe a collector on pod B and wait until B has registered cross-pod
/// interest on the broker, so a publish on A is not raced against subscription
/// setup.
async fn subscribe_on_b(pods: &TwoPods, pattern: &str) -> (Clasp, ValueCollector) {
    let client = Clasp::connect_to(&pods.pod("B").url())
        .await
        .expect("pod B subscriber connect failed");
    let collector = ValueCollector::new();
    client
        .subscribe(pattern, collector.callback_ref())
        .await
        .expect("pod B subscribe failed");

    // Wait until B's SUBSCRIBE has propagated into bus interest on the broker.
    let ready = wait_for(
        || async { pods.broker.interest_count("B") > 0 },
        DEFAULT_CHECK_INTERVAL,
        Duration::from_secs(5),
    )
    .await;
    assert!(
        ready,
        "pod B never registered cross-pod interest for {pattern}"
    );

    (client, collector)
}

/// GET an address through a brand-new connection, so the value round-trips to
/// the router rather than coming from a client-side cache.
async fn fresh_get(url: &str, address: &str) -> clasp_core::Value {
    let reader = Clasp::connect_to(url).await.expect("reader connect failed");
    let value = reader.get(address).await.expect("get failed");
    reader.close().await;
    value
}

// ============================================================================
// Tests
// ============================================================================

#[tokio::test]
async fn event_crosses_from_pod_a_to_pod_b() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A publisher connect failed");
    publisher
        .emit("/room/42", 7.0)
        .await
        .expect("emit on pod A failed");

    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "subscriber on pod B should receive the event published on pod A"
    );
    let received = collector.values();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].0, "/room/42");
}

#[tokio::test]
async fn set_param_crosses_pods_and_converges_cache() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/state/**").await;

    let writer = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A writer connect failed");
    writer
        .set("/state/x", 42.0)
        .await
        .expect("set on pod A failed");

    // The Param update reaches pod B's subscriber in real time.
    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "pod B subscriber should receive the cross-pod Param update"
    );
    assert_eq!(collector.values()[0].0, "/state/x");

    // Pod B's cache converged: a GET on B returns the value written on A, even
    // though no client ever wrote it on B. The fan-out fires only after
    // apply_remote, so once the subscriber has seen the update the value is
    // already in B's state. A fresh client is used because `Clasp::get` returns
    // a client-side cached value when present; a new connection forces the GET
    // to round-trip to pod B's router.
    assert_eq!(
        fresh_get(&pods.pod("B").url(), "/state/x").await,
        clasp_core::Value::Float(42.0),
        "pod B's cache should hold the value set on pod A"
    );

    // A second SET on A bumps the revision; pod B adopts the newer value.
    writer
        .set("/state/x", 100.0)
        .await
        .expect("second set on pod A failed");
    assert!(
        collector.wait_for_count(2, Duration::from_secs(5)).await,
        "pod B should receive the updated Param"
    );
    assert_eq!(
        fresh_get(&pods.pod("B").url(), "/state/x").await,
        clasp_core::Value::Float(100.0),
        "pod B's cache should converge to the newer value"
    );

    // The Param subject crossed the bus to B.
    assert!(
        pods.broker
            .forwarded_to("B")
            .iter()
            .any(|s| s == "clasp.state.x"),
        "the Param SET subject should be forwarded across the bus to B"
    );
}

#[tokio::test]
async fn unsubscribed_subject_is_not_forwarded() {
    let pods = two_pods().await;
    // B is interested only in /room/**.
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A publisher connect failed");

    // A publishes outside B's interest: it must NOT cross the bus.
    publisher
        .emit("/other/99", 1.0)
        .await
        .expect("emit /other/99 failed");

    // Then A publishes inside B's interest. When this matching event arrives,
    // the non-matching one had ample time to arrive too, so its absence is a
    // real filtering result and not just latency.
    publisher
        .emit("/room/7", 2.0)
        .await
        .expect("emit /room/7 failed");

    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "the matching event should still cross the bus"
    );
    // Give any erroneously forwarded /other/99 a chance to show up late.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let received = collector.values();
    assert_eq!(
        received.len(),
        1,
        "only the matching event should be delivered, got {received:?}"
    );
    assert_eq!(received[0].0, "/room/7");
    assert!(
        !collector.has_address("/other/99"),
        "an event outside pod B's interest must not be forwarded across pods"
    );

    // Assert at the BUS boundary, not just the subscriber: B's local trie would
    // also drop /other/99, so the subscriber-level check above cannot by itself
    // distinguish bus-interest filtering from local filtering. The forwarded log
    // proves the bus withheld the non-matching subject. This is what fails if
    // `BusInterest` over-subscribes (e.g. to `clasp.>`).
    let forwarded = pods.broker.forwarded_to("B");
    assert!(
        forwarded.iter().any(|s| s == "clasp.room.7"),
        "the matching subject should be forwarded across the bus to B, got {forwarded:?}"
    );
    assert!(
        !forwarded.iter().any(|s| s.starts_with("clasp.other")),
        "a subject outside B's bus interest must never be forwarded across the bus, got {forwarded:?}"
    );
}

#[tokio::test]
async fn globstar_interest_matches_deeply_nested_address() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A publisher connect failed");
    publisher
        .emit("/room/42/deep/nested/path", 3.0)
        .await
        .expect("emit deep address failed");

    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "a `/room/**` subscriber should receive a deeply nested address across pods"
    );
    assert_eq!(collector.values()[0].0, "/room/42/deep/nested/path");
}

#[tokio::test]
async fn single_segment_wildcard_does_not_cross_extra_depth() {
    let pods = two_pods().await;
    // `/sensors/*` matches exactly one segment under /sensors.
    let (_sub, collector) = subscribe_on_b(&pods, "/sensors/*").await;

    let publisher = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A publisher connect failed");

    // Too deep for a single-segment wildcard: must not cross.
    publisher
        .emit("/sensors/temp/inner", 9.0)
        .await
        .expect("emit deep sensor failed");
    // Exactly one segment: must cross.
    publisher
        .emit("/sensors/temp", 8.0)
        .await
        .expect("emit sensor failed");

    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "the single-segment address should cross the bus"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    let received = collector.values();
    assert_eq!(
        received.len(),
        1,
        "only the single-segment address should match `/sensors/*`, got {received:?}"
    );
    assert_eq!(received[0].0, "/sensors/temp");

    // Assert at the bus boundary: the too-deep subject must be filtered by the
    // single-token `*` interest, not merely by B's local trie. This fails if
    // `subject_matches`/the mapping treats `*` as multi-token.
    let forwarded = pods.broker.forwarded_to("B");
    assert!(
        forwarded.iter().any(|s| s == "clasp.sensors.temp"),
        "the single-segment subject should be forwarded across the bus, got {forwarded:?}"
    );
    assert!(
        !forwarded.iter().any(|s| s.starts_with("clasp.sensors.temp.")),
        "a subject too deep for `clasp.sensors.*` must not be forwarded across the bus, got {forwarded:?}"
    );
}

#[tokio::test]
async fn bundle_set_and_publish_cross_pods() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/**").await;

    let writer = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A writer connect failed");

    // A bundle carries a Param SET and an Event PUBLISH; both inner messages
    // must cross the bus as individual signals to their own subjects.
    let messages = vec![
        clasp_core::Message::Set(clasp_core::SetMessage {
            address: "/state/y".to_string(),
            value: clasp_core::Value::Int(11),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }),
        clasp_core::Message::Publish(clasp_core::PublishMessage {
            address: "/room/9".to_string(),
            signal: Some(clasp_core::SignalType::Event),
            value: None,
            payload: Some(clasp_core::Value::Int(99)),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }),
    ];
    writer.bundle(messages).await.expect("bundle failed");

    assert!(
        collector.wait_for_count(2, Duration::from_secs(5)).await,
        "both bundled messages should cross to pod B"
    );
    let addrs: Vec<String> = collector.values().into_iter().map(|(a, _)| a).collect();
    assert!(
        addrs.contains(&"/state/y".to_string()),
        "the bundled SET should cross, got {addrs:?}"
    );
    assert!(
        addrs.contains(&"/room/9".to_string()),
        "the bundled PUBLISH should cross, got {addrs:?}"
    );

    // The bundled SET also converged pod B's cache.
    assert_eq!(
        fresh_get(&pods.pod("B").url(), "/state/y").await,
        clasp_core::Value::Int(11),
        "the bundled SET should converge pod B's cache"
    );
}

#[tokio::test]
async fn gesture_forward_crosses_pods() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/input/**").await;

    let writer = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A writer connect failed");

    // A gesture Start is forwarded immediately (the `Forward` branch), not
    // buffered, so it must cross the bus right away.
    writer
        .gesture("/input/touch", 1, clasp_core::GesturePhase::Start, 0.5)
        .await
        .expect("gesture start failed");

    assert!(
        collector.wait_for_count(1, Duration::from_secs(5)).await,
        "a gesture Start should cross to pod B"
    );
    assert_eq!(collector.values()[0].0, "/input/touch");
}

#[tokio::test]
async fn buffered_gesture_move_crosses_pods_via_flush() {
    let pods = two_pods().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/drag/**").await;

    let writer = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A writer connect failed");

    // Start registers the gesture (and crosses via the Forward branch). The
    // Move is buffered by coalescing and only emitted by the background flush
    // task after the coalesce interval, so it exercises the flush-task bus hop.
    writer
        .gesture("/drag/x", 7, clasp_core::GesturePhase::Start, 0.1)
        .await
        .expect("gesture start failed");
    writer
        .gesture("/drag/x", 7, clasp_core::GesturePhase::Move, 0.9)
        .await
        .expect("gesture move failed");

    // The buffered Move (value 0.9) must reach pod B via the flush task.
    assert!(
        wait_for(
            || async {
                collector
                    .values_for("/drag/x")
                    .contains(&clasp_core::Value::Float(0.9))
            },
            DEFAULT_CHECK_INTERVAL,
            Duration::from_secs(5),
        )
        .await,
        "the buffered gesture move should cross to pod B via the flush task"
    );
}

/// NATS delivers a message once per matching subscription. Pod B holds two
/// overlapping subscriptions here (`clasp.a.>` from the `/a/**` client and
/// `clasp.a.b` from the `/a/b` client), so one publish to `/a/b` reaches pod B
/// twice. Without duplicate suppression in the bus, each copy is fanned out to
/// BOTH clients and each sees the Event twice.
#[tokio::test]
async fn overlapping_interest_delivers_an_event_exactly_once_per_client() {
    let pods = two_pods().await;

    let wide = Clasp::connect_to(&pods.pod("B").url())
        .await
        .expect("pod B wide subscriber connect failed");
    let wide_seen = ValueCollector::new();
    wide.subscribe("/a/**", wide_seen.callback_ref())
        .await
        .expect("subscribe /a/** failed");

    let narrow = Clasp::connect_to(&pods.pod("B").url())
        .await
        .expect("pod B narrow subscriber connect failed");
    let narrow_seen = ValueCollector::new();
    narrow
        .subscribe("/a/b", narrow_seen.callback_ref())
        .await
        .expect("subscribe /a/b failed");

    // `/a/**` registers `clasp.a.>` and `clasp.a`; `/a/b` adds `clasp.a.b`.
    let ready = wait_for(
        || async { pods.broker.interest_count("B") >= 3 },
        DEFAULT_CHECK_INTERVAL,
        Duration::from_secs(5),
    )
    .await;
    assert!(ready, "pod B never registered both overlapping interests");

    let publisher = Clasp::connect_to(&pods.pod("A").url())
        .await
        .expect("pod A publisher connect failed");
    publisher.emit("/a/b", 1.0).await.expect("emit failed");
    // A second, distinct Event must still get through: suppression is per
    // signal, not per subject.
    publisher.emit("/a/b", 2.0).await.expect("emit failed");

    assert!(
        wide_seen.wait_for_count(2, Duration::from_secs(5)).await,
        "the /a/** client should receive both events"
    );
    assert!(
        narrow_seen.wait_for_count(2, Duration::from_secs(5)).await,
        "the /a/b client should receive both events"
    );
    // Let any duplicate copies arrive.
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The harness really did produce the overlap, so the assertions below are
    // not vacuous: two publishes, two matching subscriptions each.
    assert_eq!(
        pods.broker.matched_count("B", "clasp.a.b"),
        4,
        "the fabric should hand pod B one copy per matching subscription"
    );
    assert_eq!(
        pods.broker
            .forwarded_to("B")
            .iter()
            .filter(|s| *s == "clasp.a.b")
            .count(),
        2,
        "pod B's bus should forward each signal to its router once"
    );

    let expected = vec![clasp_core::Value::Float(1.0), clasp_core::Value::Float(2.0)];
    assert_eq!(
        wide_seen.values_for("/a/b"),
        expected,
        "the /a/** client must receive each event exactly once"
    );
    assert_eq!(
        narrow_seen.values_for("/a/b"),
        expected,
        "the /a/b client must receive each event exactly once"
    );
}

/// A pod at its bus subject limit refuses a SUBSCRIBE to a new pattern with
/// ERROR 429, keeps serving patterns it already holds, and registers no
/// interest for the refused one.
#[tokio::test]
async fn a_pod_at_its_bus_subject_limit_refuses_new_patterns() {
    let wiring = Wiring {
        max_bus_subjects: 1,
        ..Wiring::bus_only()
    };
    let pods = Cluster::start(&["A", "B"], wiring).await;
    let (first, _) = subscribe_on_b(&pods, "/room/*").await;
    let held = pods.broker.interest_count("B");

    let second = Clasp::connect_to(&pods.pod("B").url()).await.unwrap();
    second.subscribe("/room/*", |_, _| {}).await.unwrap();
    second.subscribe("/lights/*", |_, _| {}).await.unwrap();
    let refused = wait_for(
        || async { second.last_error().is_some_and(|e| e.code == 429) },
        DEFAULT_CHECK_INTERVAL,
        Duration::from_secs(5),
    )
    .await;
    assert!(refused, "a new pattern past the limit gets 429");
    assert_eq!(pods.broker.interest_count("B"), held, "no new interest");
    assert!(
        second
            .last_error()
            .and_then(|e| e.address)
            .is_some_and(|a| a == "/lights/*"),
        "the held pattern was accepted, the new one refused"
    );
    first.close().await;
    second.close().await;
}
