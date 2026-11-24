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

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use clasp_bus::{BusResult, InboundSignal, SignalBus, SignalDeduper};
use clasp_client::Clasp;
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::{wait_for, TestRouter, ValueCollector, DEFAULT_CHECK_INTERVAL};
use tokio::sync::mpsc;

// ============================================================================
// NATS-style subject matching
// ============================================================================

/// Match a concrete published `subject` against a subscribed `pattern` using
/// NATS subject-wildcard rules: `*` matches exactly one token, a trailing `>`
/// matches one or more trailing tokens, every other token matches literally.
///
/// This mirrors what a NATS server does internally so the loopback delivers
/// exactly the subjects a real bus would. The CLASP-to-NATS mapping in
/// `clasp-bus` is responsible for producing patterns that are a safe superset
/// of the CLASP matches; this function only implements the NATS half.
fn subject_matches(pattern: &str, subject: &str) -> bool {
    let pat: Vec<&str> = pattern.split('.').collect();
    let sub: Vec<&str> = subject.split('.').collect();
    for (i, token) in pat.iter().enumerate() {
        match *token {
            // `>` is only meaningful as the final token and matches one or more
            // remaining tokens.
            ">" => return i + 1 == pat.len() && sub.len() > i,
            // `*` matches any single token, but a token must exist there.
            "*" => {
                if i >= sub.len() {
                    return false;
                }
            }
            literal => {
                if i >= sub.len() || sub[i] != literal {
                    return false;
                }
            }
        }
    }
    // No `>` consumed the tail, so the lengths must match exactly.
    pat.len() == sub.len()
}

// ============================================================================
// LoopbackBus: an in-process stand-in for NatsSignalBus
// ============================================================================

/// Per-pod state held by the broker: the channel into that pod's router, the
/// set of subjects the pod has registered interest in, and the receive-side
/// duplicate suppression of that pod's bus.
struct PodEntry {
    inbound: mpsc::Sender<InboundSignal>,
    interest: HashSet<String>,
    /// The same deduper `NatsSignalBus` shares between its reader tasks. It
    /// lives here because this is where the pod's "readers" run.
    dedup: SignalDeduper,
}

/// The shared fabric connecting the pods. Stands in for the NATS server: it
/// holds every pod's inbound channel and interest set and routes published
/// subjects to the interested peers.
struct LoopbackBroker {
    pods: Mutex<HashMap<String, PodEntry>>,
    /// Every `(target_pod, subject)` actually forwarded across the bus. Lets a
    /// test assert at the BUS layer, independent of a receiving pod's local
    /// trie: the local trie would also drop an unwanted address, so a
    /// subscriber-level assertion alone cannot tell bus-interest filtering from
    /// local filtering.
    forwarded: Mutex<Vec<(String, String)>>,
    /// Every `(target_pod, subject)` copy the fabric produced, one per matching
    /// subscription, whether or not the receiving bus then forwarded it. A
    /// pod with overlapping interest shows up here more than once per publish.
    matched: Mutex<Vec<(String, String)>>,
}

impl LoopbackBroker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            pods: Mutex::new(HashMap::new()),
            forwarded: Mutex::new(Vec::new()),
            matched: Mutex::new(Vec::new()),
        })
    }

    /// Register a pod, returning its per-pod bus handle plus the inbound
    /// receiver to hand to `Router::with_signal_bus`.
    fn pod(self: &Arc<Self>, id: &str) -> (Arc<LoopbackBus>, mpsc::Receiver<InboundSignal>) {
        let (tx, rx) = mpsc::channel(256);
        self.pods.lock().unwrap().insert(
            id.to_string(),
            PodEntry {
                inbound: tx,
                interest: HashSet::new(),
                dedup: SignalDeduper::new(),
            },
        );
        let bus = Arc::new(LoopbackBus {
            broker: Arc::clone(self),
            id: id.to_string(),
            next_seq: AtomicU64::new(1),
        });
        (bus, rx)
    }

    fn register_interest(&self, pod: &str, subject: &str) {
        if let Some(entry) = self.pods.lock().unwrap().get_mut(pod) {
            entry.interest.insert(subject.to_string());
        }
    }

    fn drop_interest(&self, pod: &str, subject: &str) {
        if let Some(entry) = self.pods.lock().unwrap().get_mut(pod) {
            entry.interest.remove(subject);
        }
    }

    /// Number of subjects a pod currently has interest in (test readiness probe).
    fn interest_count(&self, pod: &str) -> usize {
        self.pods
            .lock()
            .unwrap()
            .get(pod)
            .map(|e| e.interest.len())
            .unwrap_or(0)
    }

    /// Deliver a published subject to every pod OTHER than the origin, once
    /// for EACH of that pod's registered subjects that matches it. That is
    /// what NATS does: delivery is per matching subscription, not per pod, so
    /// a pod with overlapping interest (`clasp.a.>` and `clasp.a.b`) is handed
    /// the same message twice. Skipping the origin is the loop prevention NATS
    /// does via origin filtering: the origin already fanned the signal out to
    /// its own local subscribers before publishing.
    ///
    /// Each copy then goes through the receiving pod's deduper, keyed on the
    /// publisher's `(origin, seq)` stamp, exactly as a `NatsSignalBus` reader
    /// does before handing a signal to the router. Only first sightings reach
    /// the pod's inbound channel.
    fn deliver(&self, origin: &str, seq: u64, subject: &str, payload: Bytes) {
        // Decide under the lock, then send outside it so no lock is held
        // across the channel push.
        let mut copies = Vec::new();
        let mut targets: Vec<(String, mpsc::Sender<InboundSignal>)> = Vec::new();
        {
            let mut pods = self.pods.lock().unwrap();
            for (id, entry) in pods.iter_mut().filter(|(id, _)| id.as_str() != origin) {
                let matching = entry
                    .interest
                    .iter()
                    .filter(|s| subject_matches(s, subject))
                    .count();
                for _ in 0..matching {
                    copies.push((id.clone(), subject.to_string()));
                    if entry.dedup.first_sighting(origin, seq) {
                        targets.push((id.clone(), entry.inbound.clone()));
                    }
                }
            }
        }
        self.matched.lock().unwrap().extend(copies);
        let mut log = self.forwarded.lock().unwrap();
        for (pod, tx) in targets {
            log.push((pod, subject.to_string()));
            // A full channel in a test is a real failure that surfaces as a
            // missing delivery, so a dropped try_send is acceptable here.
            let _ = tx.try_send(InboundSignal {
                subject: subject.to_string(),
                origin: origin.to_string(),
                payload: payload.to_vec(),
            });
        }
    }

    /// Subjects the bus actually forwarded to `pod`. Used to assert bus-interest
    /// filtering at the bus boundary, before any receiving-pod local trie.
    fn forwarded_to(&self, pod: &str) -> Vec<String> {
        self.forwarded
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == pod)
            .map(|(_, subject)| subject.clone())
            .collect()
    }
}

impl LoopbackBroker {
    /// How many copies of `subject` the fabric produced for `pod`, one per
    /// matching subscription.
    fn matched_count(&self, pod: &str, subject: &str) -> usize {
        self.matched
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, s)| p == pod && s == subject)
            .count()
    }
}

/// A per-pod `SignalBus` handle over a shared `LoopbackBroker`. `is_local` is
/// false so the router treats it as a real cross-pod bus and exercises the full
/// publish and interest path.
struct LoopbackBus {
    broker: Arc<LoopbackBroker>,
    id: String,
    /// Per-bus publish sequence, stamped on every signal like the
    /// `NatsSignalBus` envelope, so receivers can tell copies of one signal
    /// from distinct signals.
    next_seq: AtomicU64,
}

#[async_trait]
impl SignalBus for LoopbackBus {
    async fn publish(&self, subject: &str, payload: Bytes) -> BusResult<()> {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        self.broker.deliver(&self.id, seq, subject, payload);
        Ok(())
    }

    async fn subscribe(&self, subject: &str) -> BusResult<()> {
        self.broker.register_interest(&self.id, subject);
        Ok(())
    }

    async fn unsubscribe(&self, subject: &str) -> BusResult<()> {
        self.broker.drop_interest(&self.id, subject);
        Ok(())
    }

    fn is_local(&self) -> bool {
        false
    }
}

// ============================================================================
// Harness
// ============================================================================

/// Default test config (Open mode, no rate limiting) matching `TestRouter::start`.
fn test_config() -> RouterConfig {
    RouterConfig {
        name: "Bus Test Router".to_string(),
        max_sessions: 100,
        session_timeout: 60,
        features: vec![
            "param".to_string(),
            "event".to_string(),
            "stream".to_string(),
        ],
        security_mode: clasp_core::SecurityMode::Open,
        max_subscriptions_per_session: 1000,
        gesture_coalescing: true,
        gesture_coalesce_interval_ms: 16,
        max_messages_per_second: 0,
        rate_limiting_enabled: false,
        state_config: clasp_router::RouterStateConfig::unlimited(),
    }
}

/// Two pods (A and B) wired together over one `LoopbackBroker`, each served on
/// its own WebSocket port.
struct TwoPods {
    broker: Arc<LoopbackBroker>,
    pod_a: TestRouter,
    pod_b: TestRouter,
}

impl TwoPods {
    async fn start() -> Self {
        let broker = LoopbackBroker::new();
        let (bus_a, rx_a) = broker.pod("A");
        let (bus_b, rx_b) = broker.pod("B");

        let router_a = Router::new(test_config()).with_signal_bus(bus_a, rx_a);
        let router_b = Router::new(test_config()).with_signal_bus(bus_b, rx_b);

        let pod_a = TestRouter::start_with_router(router_a).await;
        let pod_b = TestRouter::start_with_router(router_b).await;

        Self {
            broker,
            pod_a,
            pod_b,
        }
    }
}

/// Subscribe a collector on pod B and wait until B has registered cross-pod
/// interest on the broker, so a publish on A is not raced against subscription
/// setup.
async fn subscribe_on_b(pods: &TwoPods, pattern: &str) -> (Clasp, ValueCollector) {
    let client = Clasp::connect_to(&pods.pod_b.url())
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
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/state/**").await;

    let writer = Clasp::connect_to(&pods.pod_a.url())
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
        fresh_get(&pods.pod_b.url(), "/state/x").await,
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
        fresh_get(&pods.pod_b.url(), "/state/x").await,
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
    let pods = TwoPods::start().await;
    // B is interested only in /room/**.
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/room/**").await;

    let publisher = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;
    // `/sensors/*` matches exactly one segment under /sensors.
    let (_sub, collector) = subscribe_on_b(&pods, "/sensors/*").await;

    let publisher = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/**").await;

    let writer = Clasp::connect_to(&pods.pod_a.url())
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
        fresh_get(&pods.pod_b.url(), "/state/y").await,
        clasp_core::Value::Int(11),
        "the bundled SET should converge pod B's cache"
    );
}

#[tokio::test]
async fn gesture_forward_crosses_pods() {
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/input/**").await;

    let writer = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;
    let (_sub, collector) = subscribe_on_b(&pods, "/drag/**").await;

    let writer = Clasp::connect_to(&pods.pod_a.url())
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
    let pods = TwoPods::start().await;

    let wide = Clasp::connect_to(&pods.pod_b.url())
        .await
        .expect("pod B wide subscriber connect failed");
    let wide_seen = ValueCollector::new();
    wide.subscribe("/a/**", wide_seen.callback_ref())
        .await
        .expect("subscribe /a/** failed");

    let narrow = Clasp::connect_to(&pods.pod_b.url())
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

    let publisher = Clasp::connect_to(&pods.pod_a.url())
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
