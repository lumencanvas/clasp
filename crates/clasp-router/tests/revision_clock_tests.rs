//! Cross-pod Param revision tests: the hybrid revision clock and the origin
//! tiebreak.
//!
//! Two real WebSocket-served routers are wired together by an in-process
//! loopback bus, as in `loopback_bus_tests.rs`. This file carries its own small
//! copy of that harness so the two can change independently. The copy adds one
//! thing the original does not have: the broker can hold published signals back
//! and release them later, which lets a test make two pods write the same
//! address before either has heard from the other.
//!
//! What is proven here:
//! - a Param written many times on one pod and then written on a pod that never
//!   saw it converges to the new value on both pods;
//! - two pods that write the same new address at the same revision converge to
//!   one value, the one from the higher pod id;
//! - a pod whose clock is behind still writes past a revision it received;
//! - the mode follows the pod id the router is served with, whatever the
//!   builder order;
//! - a single node with the default bus keeps the plain 1, 2, 3 revision
//!   sequence and stamps no origin.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use clasp_bus::{BusResult, InboundSignal, SignalBus, SignalDeduper};
use clasp_client::Clasp;
use clasp_core::state::ClusterRevisions;
use clasp_core::Value;
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::{find_available_port, wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(5);

// ============================================================================
// Loopback bus (a reduced copy of the one in loopback_bus_tests.rs)
// ============================================================================

/// NATS subject matching: `*` is one token, a trailing `>` is one or more.
fn subject_matches(pattern: &str, subject: &str) -> bool {
    let pat: Vec<&str> = pattern.split('.').collect();
    let sub: Vec<&str> = subject.split('.').collect();
    for (i, token) in pat.iter().enumerate() {
        match *token {
            ">" => return i + 1 == pat.len() && sub.len() > i,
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
    pat.len() == sub.len()
}

struct PodEntry {
    inbound: mpsc::Sender<InboundSignal>,
    interest: HashSet<String>,
    dedup: SignalDeduper,
}

/// One published signal waiting in a held broker.
struct Held {
    origin: String,
    seq: u64,
    subject: String,
    payload: Bytes,
}

/// Stands in for the NATS server. Routes a published subject to every other
/// pod that registered interest in it.
struct LoopbackBroker {
    pods: Mutex<HashMap<String, PodEntry>>,
    /// `Some` while the broker is holding signals back. Published signals queue
    /// here in publish order and are delivered by [`release`](Self::release).
    held: Mutex<Option<Vec<Held>>>,
}

impl LoopbackBroker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            pods: Mutex::new(HashMap::new()),
            held: Mutex::new(None),
        })
    }

    fn pod(self: &Arc<Self>, id: &str) -> (Arc<LoopbackBus>, mpsc::Receiver<InboundSignal>) {
        let (tx, rx) = mpsc::channel(1024);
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

    fn interest_count(&self, pod: &str) -> usize {
        self.pods
            .lock()
            .unwrap()
            .get(pod)
            .map(|e| e.interest.len())
            .unwrap_or(0)
    }

    /// Start holding published signals back, as a network partition would.
    fn hold(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    /// Deliver everything held, in publish order, and stop holding.
    fn release(&self) {
        let held = self.held.lock().unwrap().take().unwrap_or_default();
        for h in held {
            self.deliver(&h.origin, h.seq, &h.subject, h.payload);
        }
    }

    fn publish(&self, origin: &str, seq: u64, subject: &str, payload: Bytes) {
        {
            let mut held = self.held.lock().unwrap();
            if let Some(queue) = held.as_mut() {
                queue.push(Held {
                    origin: origin.to_string(),
                    seq,
                    subject: subject.to_string(),
                    payload,
                });
                return;
            }
        }
        self.deliver(origin, seq, subject, payload);
    }

    /// Deliver to every pod other than the origin that has matching interest,
    /// once per signal (the pod's deduper drops the per-subscription copies).
    fn deliver(&self, origin: &str, seq: u64, subject: &str, payload: Bytes) {
        let mut targets = Vec::new();
        {
            let mut pods = self.pods.lock().unwrap();
            for (_, entry) in pods.iter_mut().filter(|(id, _)| id.as_str() != origin) {
                let matching = entry
                    .interest
                    .iter()
                    .filter(|s| subject_matches(s, subject))
                    .count();
                for _ in 0..matching {
                    if entry.dedup.first_sighting(origin, seq) {
                        targets.push(entry.inbound.clone());
                    }
                }
            }
        }
        for tx in targets {
            let _ = tx.try_send(InboundSignal {
                subject: subject.to_string(),
                origin: origin.to_string(),
                payload: payload.to_vec(),
            });
        }
    }
}

struct LoopbackBus {
    broker: Arc<LoopbackBroker>,
    id: String,
    next_seq: AtomicU64,
}

#[async_trait]
impl SignalBus for LoopbackBus {
    async fn publish(&self, subject: &str, payload: Bytes) -> BusResult<()> {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        self.broker.publish(&self.id, seq, subject, payload);
        Ok(())
    }

    async fn subscribe(&self, subject: &str) -> BusResult<()> {
        if let Some(entry) = self.broker.pods.lock().unwrap().get_mut(&self.id) {
            entry.interest.insert(subject.to_string());
        }
        Ok(())
    }

    async fn unsubscribe(&self, subject: &str) -> BusResult<()> {
        if let Some(entry) = self.broker.pods.lock().unwrap().get_mut(&self.id) {
            entry.interest.remove(subject);
        }
        Ok(())
    }

    fn is_local(&self) -> bool {
        false
    }
}

// ============================================================================
// Harness
// ============================================================================

fn test_config() -> RouterConfig {
    RouterConfig {
        name: "Revision Clock Test Router".to_string(),
        max_sessions: 100,
        session_timeout: 60,
        features: vec!["param".to_string(), "event".to_string()],
        security_mode: clasp_core::SecurityMode::Open,
        max_subscriptions_per_session: 1000,
        gesture_coalescing: true,
        gesture_coalesce_interval_ms: 16,
        max_messages_per_second: 0,
        rate_limit_burst: 0,
        rate_limiting_enabled: false,
        state_config: clasp_router::RouterStateConfig::unlimited(),
    }
}

/// A served router the test keeps a handle to, so it can read the pod's Param
/// state (value, revision, origin) directly instead of through a client.
struct Pod {
    router: Arc<Router>,
    url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Pod {
    async fn serve(router: Router) -> Self {
        let port = find_available_port().await;
        let addr = format!("127.0.0.1:{port}");
        let router = Arc::new(router);
        let served = Arc::clone(&router);
        let serve_addr = addr.clone();
        let task = tokio::spawn(async move {
            let _ = served.serve_websocket(&serve_addr).await;
        });
        let listening = wait_for(
            || {
                let addr = addr.clone();
                async move { tokio::net::TcpStream::connect(addr).await.is_ok() }
            },
            DEFAULT_CHECK_INTERVAL,
            WAIT,
        )
        .await;
        assert!(listening, "router never started listening on {addr}");
        Self {
            router,
            url: format!("ws://{addr}"),
            task,
        }
    }

    fn value(&self, address: &str) -> Option<Value> {
        self.router.state().get(address)
    }

    fn revision(&self, address: &str) -> Option<u64> {
        self.router.state().get_state(address).map(|s| s.revision)
    }

    fn origin(&self, address: &str) -> Option<String> {
        self.router
            .state()
            .get_state(address)
            .and_then(|s| s.origin)
    }

    async fn wait_value(&self, address: &str, expected: Value) -> bool {
        wait_for(
            || async { self.value(address).as_ref() == Some(&expected) },
            DEFAULT_CHECK_INTERVAL,
            WAIT,
        )
        .await
    }
}

impl Drop for Pod {
    fn drop(&mut self) {
        self.router.stop();
        self.task.abort();
    }
}

/// A router for pod `id` on the loopback bus whose revision clock always reads
/// `now` (microseconds), so the revisions it mints are known to the test.
fn router_with_fixed_clock(
    id: &str,
    now: u64,
    bus: Arc<LoopbackBus>,
    rx: mpsc::Receiver<InboundSignal>,
) -> Router {
    let router = Router::new(test_config())
        .with_pod_id(id)
        .with_signal_bus(bus, rx);
    router
        .state()
        .set_cluster_revisions(ClusterRevisions::with_clock(id, Arc::new(move || now)));
    router
}

/// Subscribe a collector on `pod` and wait until the SUBSCRIBE has become bus
/// interest, so a later publish on the other pod is not raced against it.
async fn subscribe(
    broker: &LoopbackBroker,
    pod: &Pod,
    pod_id: &str,
    pattern: &str,
) -> (Clasp, ValueCollector) {
    let before = broker.interest_count(pod_id);
    let client = Clasp::connect_to(&pod.url).await.expect("connect failed");
    let collector = ValueCollector::new();
    client
        .subscribe(pattern, collector.callback_ref())
        .await
        .expect("subscribe failed");
    let ready = wait_for(
        || async { broker.interest_count(pod_id) > before },
        DEFAULT_CHECK_INTERVAL,
        WAIT,
    )
    .await;
    assert!(
        ready,
        "pod {pod_id} never registered interest for {pattern}"
    );
    (client, collector)
}

// ============================================================================
// Tests
// ============================================================================

/// The reconnect-to-another-pod case. A client writes an address fifty times on
/// pod A, then writes it once on pod B, which has never held that address. With
/// per-pod counters B would mint revision 1 and A (at revision 50) would drop
/// it; with the hybrid clock B's write is the newest everywhere.
#[tokio::test]
async fn param_written_fifty_times_then_moved_to_another_pod_converges() {
    let broker = LoopbackBroker::new();
    let (bus_a, rx_a) = broker.pod("A");
    let (bus_b, rx_b) = broker.pod("B");
    let pod_a = Pod::serve(
        Router::new(test_config())
            .with_pod_id("A")
            .with_signal_bus(bus_a, rx_a),
    )
    .await;
    let pod_b = Pod::serve(
        Router::new(test_config())
            .with_pod_id("B")
            .with_signal_bus(bus_b, rx_b),
    )
    .await;

    // A watcher on A gives pod A bus interest in the address, so B's later
    // write is delivered to A. Pod B has no interest and never sees A's writes.
    let (_watcher_a, seen_on_a) = subscribe(&broker, &pod_a, "A", "/move/**").await;

    let writer = Clasp::connect_to(&pod_a.url).await.expect("connect A");
    for i in 1..=50 {
        writer.set("/move/x", i as f64).await.expect("set on A");
    }
    assert!(
        pod_a.wait_value("/move/x", Value::Float(50.0)).await,
        "pod A should hold the fiftieth write"
    );
    assert_eq!(
        pod_b.value("/move/x"),
        None,
        "pod B has no interest in the address, so it holds no copy"
    );
    writer.close().await;

    // The client reconnects to pod B and writes once.
    let moved = Clasp::connect_to(&pod_b.url).await.expect("connect B");
    moved.set("/move/x", 999.0).await.expect("set on B");
    assert!(
        pod_b.wait_value("/move/x", Value::Float(999.0)).await,
        "pod B should hold its own write"
    );

    assert!(
        pod_a.wait_value("/move/x", Value::Float(999.0)).await,
        "pod A must adopt the write made on pod B; it holds {:?} at revision {:?}",
        pod_a.value("/move/x"),
        pod_a.revision("/move/x"),
    );
    assert_eq!(
        pod_a.revision("/move/x"),
        pod_b.revision("/move/x"),
        "both pods hold the same revision"
    );
    assert_eq!(
        seen_on_a.values().last().map(|(_, v)| v.clone()),
        Some(Value::Float(999.0)),
        "the watcher on pod A saw the moved write last"
    );

    // And back again: with B now interested, a further write on A is newer than
    // B's and is adopted there.
    let (_watcher_b, _seen_on_b) = subscribe(&broker, &pod_b, "B", "/move/**").await;
    let back = Clasp::connect_to(&pod_a.url).await.expect("reconnect A");
    back.set("/move/x", 1000.0).await.expect("set on A again");
    assert!(pod_a.wait_value("/move/x", Value::Float(1000.0)).await);
    assert!(
        pod_b.wait_value("/move/x", Value::Float(1000.0)).await,
        "pod B must adopt the later write made on pod A"
    );
    assert_eq!(pod_a.revision("/move/x"), pod_b.revision("/move/x"));
}

/// Two pods write the same new address while the bus is partitioned, so each
/// applies its own write before hearing of the other's. Both must end on one
/// value. With per-pod counters both sit at revision 1 and each rejects the
/// other for good.
#[tokio::test]
async fn concurrent_first_writes_converge_to_the_higher_origin() {
    let broker = LoopbackBroker::new();
    let (bus_a, rx_a) = broker.pod("A");
    let (bus_b, rx_b) = broker.pod("B");
    // Both pods read the same instant, so both mint the same revision.
    const NOW: u64 = 1_700_000_000_000_000;
    let pod_a = Pod::serve(router_with_fixed_clock("A", NOW, bus_a, rx_a)).await;
    let pod_b = Pod::serve(router_with_fixed_clock("B", NOW, bus_b, rx_b)).await;

    let (_watcher_a, _seen_a) = subscribe(&broker, &pod_a, "A", "/tie/**").await;
    let (_watcher_b, seen_b) = subscribe(&broker, &pod_b, "B", "/tie/**").await;

    broker.hold();
    let on_a = Clasp::connect_to(&pod_a.url).await.expect("connect A");
    let on_b = Clasp::connect_to(&pod_b.url).await.expect("connect B");
    on_a.set("/tie/x", 1.0).await.expect("set on A");
    on_b.set("/tie/x", 2.0).await.expect("set on B");
    assert!(pod_a.wait_value("/tie/x", Value::Float(1.0)).await);
    assert!(pod_b.wait_value("/tie/x", Value::Float(2.0)).await);
    assert_eq!(pod_a.revision("/tie/x"), Some(NOW), "the tie is real");
    assert_eq!(pod_b.revision("/tie/x"), Some(NOW), "the tie is real");
    assert_eq!(pod_a.origin("/tie/x").as_deref(), Some("A"));
    assert_eq!(pod_b.origin("/tie/x").as_deref(), Some("B"));

    // Heal the partition. A marker event published on A after the release
    // travels behind A's SET on the same channel, so once B's watcher has seen
    // the marker, B has already judged A's SET.
    broker.release();
    on_a.emit("/tie/marker", 0.0).await.expect("marker");
    assert!(
        wait_for(
            || async { seen_b.has_address("/tie/marker") },
            DEFAULT_CHECK_INTERVAL,
            WAIT,
        )
        .await,
        "pod B never received the marker"
    );

    assert!(
        pod_a.wait_value("/tie/x", Value::Float(2.0)).await,
        "pod A must adopt the write of the higher pod id; A holds {:?}, B holds {:?}",
        pod_a.value("/tie/x"),
        pod_b.value("/tie/x"),
    );
    assert_eq!(
        pod_b.value("/tie/x"),
        Some(Value::Float(2.0)),
        "pod B keeps its own write: it has the higher pod id"
    );
    for pod in [&pod_a, &pod_b] {
        assert_eq!(pod.revision("/tie/x"), Some(NOW));
        assert_eq!(pod.origin("/tie/x").as_deref(), Some("B"));
    }
}

/// Clock skew: pod B's clock is far behind pod A's. Once B has received A's
/// write, B's own next write must still be newer than it, on both pods.
#[tokio::test]
async fn a_pod_with_a_slow_clock_still_writes_past_a_revision_it_received() {
    const FAST: u64 = 1_700_000_000_000_000;
    const SLOW: u64 = 1_600_000_000_000_000;
    let broker = LoopbackBroker::new();
    let (bus_a, rx_a) = broker.pod("A");
    let (bus_b, rx_b) = broker.pod("B");
    let pod_a = Pod::serve(router_with_fixed_clock("A", FAST, bus_a, rx_a)).await;
    let pod_b = Pod::serve(router_with_fixed_clock("B", SLOW, bus_b, rx_b)).await;
    let (_watcher_a, _seen_a) = subscribe(&broker, &pod_a, "A", "/skew/**").await;
    let (_watcher_b, _seen_b) = subscribe(&broker, &pod_b, "B", "/skew/**").await;

    let on_a = Clasp::connect_to(&pod_a.url).await.expect("connect A");
    on_a.set("/skew/x", 1.0).await.expect("set on A");
    assert!(pod_b.wait_value("/skew/x", Value::Float(1.0)).await);
    assert_eq!(pod_b.revision("/skew/x"), Some(FAST));

    let on_b = Clasp::connect_to(&pod_b.url).await.expect("connect B");
    on_b.set("/skew/x", 2.0).await.expect("set on B");
    assert!(
        pod_a.wait_value("/skew/x", Value::Float(2.0)).await,
        "pod A must adopt the slow pod's later write"
    );
    for pod in [&pod_a, &pod_b] {
        assert_eq!(pod.revision("/skew/x"), Some(FAST + 1));
        assert_eq!(pod.origin("/skew/x").as_deref(), Some("B"));
    }
}

/// The mode is resolved when the router is served, so a pod id given after the
/// signal bus is still the origin stamped on local writes, and revisions come
/// from the wall clock.
#[tokio::test]
async fn pod_id_set_after_the_signal_bus_is_the_stamped_origin() {
    let broker = LoopbackBroker::new();
    let (bus, rx) = broker.pod("late-id");
    let router = Router::new(test_config())
        .with_signal_bus(bus, rx)
        .with_pod_id("late-id");
    assert_eq!(
        router.state().cluster_origin(),
        None,
        "nothing is switched on before the router is served"
    );
    let pod = Pod::serve(router).await;

    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    let client = Clasp::connect_to(&pod.url).await.expect("connect");
    client.set("/late/x", 1.0).await.expect("set");
    assert!(pod.wait_value("/late/x", Value::Float(1.0)).await);

    assert_eq!(
        pod.router.state().cluster_origin().as_deref(),
        Some("late-id")
    );
    assert_eq!(pod.origin("/late/x").as_deref(), Some("late-id"));
    let first = pod.revision("/late/x").unwrap();
    assert!(
        first >= before,
        "a cluster revision is wall-clock microseconds, got {first}"
    );

    client.set("/late/x", 2.0).await.expect("set");
    assert!(pod.wait_value("/late/x", Value::Float(2.0)).await);
    assert!(pod.revision("/late/x").unwrap() > first, "strictly forward");
}

/// A single node on the default in-process bus must keep minting 1, 2, 3 and
/// must not stamp an origin.
#[tokio::test]
async fn default_single_node_revision_sequence_is_unchanged() {
    let pod = Pod::serve(Router::new(test_config())).await;
    let client = Clasp::connect_to(&pod.url).await.expect("connect");

    for (i, expected_revision) in [(10.0, 1u64), (20.0, 2), (30.0, 3)] {
        client.set("/plain/x", i).await.expect("set");
        assert!(pod.wait_value("/plain/x", Value::Float(i)).await);
        assert_eq!(pod.revision("/plain/x"), Some(expected_revision));
    }
    assert_eq!(pod.origin("/plain/x"), None, "no origin on a single node");
}

/// `with_journal` after `with_signal_bus` (and a pod id after both) must still
/// leave the served state in cluster revision mode under the final pod id.
#[cfg(feature = "journal")]
#[tokio::test]
async fn cluster_revisions_survive_a_journal_configured_after_the_bus() {
    let broker = LoopbackBroker::new();
    let (bus, rx) = broker.pod("journaled");
    let router = Router::new(test_config())
        .with_signal_bus(bus, rx)
        .with_journal(Arc::new(clasp_journal::MemoryJournal::new(64)))
        .with_pod_id("journaled");
    let pod = Pod::serve(router).await;

    let client = Clasp::connect_to(&pod.url).await.expect("connect");
    client.set("/j/x", 1.0).await.expect("set");
    assert!(pod.wait_value("/j/x", Value::Float(1.0)).await);
    assert_eq!(pod.origin("/j/x").as_deref(), Some("journaled"));
    assert!(pod.revision("/j/x").unwrap() > 1_600_000_000_000_000);
}
