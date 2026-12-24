//! Shared harness for the in-process multi-pod tests.
//!
//! `LoopbackBroker` and `LoopbackBus` stand in for a NATS server and
//! `NatsSignalBus`: a publish on one pod is delivered into the inbound channel
//! of every OTHER pod that registered interest in the subject, once per
//! matching subscription as NATS does, with the receiving side suppressing
//! the duplicates. Honoring interest is the point. A bus that forwarded
//! everything would hide a broken interest registration, including a missing
//! mailbox subscription.
//!
//! `Cluster` serves N real WebSocket routers over one broker, optionally
//! sharing one `InMemoryPresence` so they can route to each other's sessions.

// Each test binary uses its own subset of this module.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use clasp_bus::{BusResult, InboundSignal, SignalBus, SignalDeduper};
use clasp_presence::{InMemoryPresence, PresenceError, PresenceResult, PresenceStore};
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::TestRouter;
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
pub fn subject_matches(pattern: &str, subject: &str) -> bool {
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
pub struct PodEntry {
    inbound: mpsc::Sender<InboundSignal>,
    interest: HashSet<String>,
    /// The same deduper `NatsSignalBus` shares between its reader tasks. It
    /// lives here because this is where the pod's "readers" run.
    dedup: SignalDeduper,
}

/// The shared fabric connecting the pods. Stands in for the NATS server: it
/// holds every pod's inbound channel and interest set and routes published
/// subjects to the interested peers.
pub struct LoopbackBroker {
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
    /// Every `(pod, subject)` subscribe call, in order.
    subscribes: Mutex<Vec<(String, String)>>,
    /// Sequence numbers for [`inject`](Self::inject), kept far above any
    /// per-bus publish sequence so an injected frame is never mistaken for a
    /// duplicate of a real one.
    injected_seq: AtomicU64,
}

impl LoopbackBroker {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            pods: Mutex::new(HashMap::new()),
            forwarded: Mutex::new(Vec::new()),
            matched: Mutex::new(Vec::new()),
            subscribes: Mutex::new(Vec::new()),
            injected_seq: AtomicU64::new(1 << 40),
        })
    }

    /// Register a pod, returning its per-pod bus handle plus the inbound
    /// receiver to hand to `Router::with_signal_bus`.
    pub fn pod(self: &Arc<Self>, id: &str) -> (Arc<LoopbackBus>, mpsc::Receiver<InboundSignal>) {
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

    pub fn register_interest(&self, pod: &str, subject: &str) {
        self.subscribes
            .lock()
            .unwrap()
            .push((pod.to_string(), subject.to_string()));
        if let Some(entry) = self.pods.lock().unwrap().get_mut(pod) {
            entry.interest.insert(subject.to_string());
        }
    }

    /// How many times `pod` has called subscribe for `subject`. The interest
    /// set is idempotent, so only this shows a repeated subscribe.
    pub fn subscribe_calls(&self, pod: &str, subject: &str) -> usize {
        self.subscribes
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, s)| p == pod && s == subject)
            .count()
    }

    pub fn drop_interest(&self, pod: &str, subject: &str) {
        if let Some(entry) = self.pods.lock().unwrap().get_mut(pod) {
            entry.interest.remove(subject);
        }
    }

    /// Number of subjects a pod currently has interest in (test readiness
    /// probe). Like [`interests`](Self::interests), leaves out the pod's
    /// state-sync subjects.
    pub fn interest_count(&self, pod: &str) -> usize {
        self.interests(pod).len()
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
    pub fn deliver(&self, origin: &str, seq: u64, subject: &str, payload: Bytes) {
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
    /// Leaves out state-sync traffic, like [`forwarded`](Self::forwarded).
    pub fn forwarded_to(&self, pod: &str) -> Vec<String> {
        self.forwarded()
            .into_iter()
            .filter(|(p, _)| p == pod)
            .map(|(_, subject)| subject)
            .collect()
    }

    /// Every `(target_pod, subject)` of state-sync traffic (late-joiner state
    /// requests and replies, and pod beats) the bus forwarded, in order.
    pub fn state_sync_forwarded(&self) -> Vec<(String, String)> {
        self.forwarded
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, subject)| is_state_sync(subject))
            .cloned()
            .collect()
    }

    /// The mailbox subjects a pod has subscribed, sorted.
    pub fn mailboxes(&self, pod: &str) -> Vec<String> {
        let mut subjects: Vec<String> = self
            .pods
            .lock()
            .unwrap()
            .get(pod)
            .map(|e| {
                e.interest
                    .iter()
                    .filter(|s| clasp_bus::is_delivery_subject(s))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        subjects.sort();
        subjects
    }

    /// The state-sync subjects a pod has subscribed, sorted.
    pub fn state_sync_interests(&self, pod: &str) -> Vec<String> {
        let mut subjects: Vec<String> = self
            .pods
            .lock()
            .unwrap()
            .get(pod)
            .map(|e| {
                e.interest
                    .iter()
                    .filter(|s| is_state_sync(s))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        subjects.sort();
        subjects
    }
}

/// Whether `subject` is pod-to-pod late-joiner state traffic. Every pod with
/// a bus holds these subjects, so the interest and traffic accessors that
/// tests use to check address and mailbox routing leave them out.
fn is_state_sync(subject: &str) -> bool {
    clasp_bus::is_state_sync_subject(subject)
}

impl LoopbackBroker {
    /// The address subjects a pod currently has interest in, sorted: not its
    /// state-sync subjects (see [`state_sync_interests`](Self::state_sync_interests))
    /// nor its mailbox (see [`mailboxes`](Self::mailboxes)), which every pod
    /// on a bus holds.
    pub fn interests(&self, pod: &str) -> Vec<String> {
        let mut subjects: Vec<String> = self
            .pods
            .lock()
            .unwrap()
            .get(pod)
            .map(|e| {
                e.interest
                    .iter()
                    .filter(|s| !is_state_sync(s) && !clasp_bus::is_delivery_subject(s))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        subjects.sort();
        subjects
    }

    /// Whether a pod has interest in exactly this subject.
    pub fn has_interest(&self, pod: &str, subject: &str) -> bool {
        self.pods
            .lock()
            .unwrap()
            .get(pod)
            .is_some_and(|e| e.interest.contains(subject))
    }

    /// Every `(target_pod, subject)` the bus forwarded, in order, leaving
    /// out state-sync traffic (see
    /// [`state_sync_forwarded`](Self::state_sync_forwarded)).
    pub fn forwarded(&self) -> Vec<(String, String)> {
        self.forwarded
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, subject)| !is_state_sync(subject))
            .cloned()
            .collect()
    }

    /// Put a payload on the fabric as if pod `origin` had published it. For
    /// tests that need a frame no router would produce.
    pub fn inject(&self, origin: &str, subject: &str, payload: Bytes) {
        let seq = self.injected_seq.fetch_add(1, Ordering::Relaxed);
        self.deliver(origin, seq, subject, payload);
    }

    /// How many copies of `subject` the fabric produced for `pod`, one per
    /// matching subscription.
    pub fn matched_count(&self, pod: &str, subject: &str) -> usize {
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
pub struct LoopbackBus {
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
pub fn test_config() -> RouterConfig {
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
        rate_limit_burst: 0,
        rate_limiting_enabled: false,
        state_config: clasp_router::RouterStateConfig::unlimited(),
    }
}

// ============================================================================
// Presence
// ============================================================================

/// One pod's connection to the shared presence store, with a switch that
/// cuts it.
///
/// While cut, every call from this pod fails and nothing reaches the store.
/// That is what the store sees of a crashed or partitioned pod: no heartbeat
/// and no unregister, so its entries simply age out. Stopping a router in
/// process is not enough to show that, because its connection tasks still run
/// their teardown and unregister cleanly.
pub struct PodPresence {
    inner: Arc<InMemoryPresence>,
    cut: AtomicBool,
}

impl PodPresence {
    pub fn new(inner: Arc<InMemoryPresence>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            cut: AtomicBool::new(false),
        })
    }

    /// Fail every later call from this pod until [`restore`](Self::restore).
    pub fn cut(&self) {
        self.cut.store(true, Ordering::SeqCst);
    }

    pub fn restore(&self) {
        self.cut.store(false, Ordering::SeqCst);
    }

    fn check(&self) -> PresenceResult<()> {
        if self.cut.load(Ordering::SeqCst) {
            Err(PresenceError::Backend("store unreachable".to_string()))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl PresenceStore for PodPresence {
    async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>> {
        self.check()?;
        self.inner.register(session_id, pod_id).await
    }

    async fn heartbeat(&self, session_ids: &[String], pod_id: &str) -> PresenceResult<Vec<String>> {
        self.check()?;
        self.inner.heartbeat(session_ids, pod_id).await
    }

    async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool> {
        self.check()?;
        self.inner.unregister(session_id, pod_id).await
    }

    async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
        self.check()?;
        self.inner.find_pod(session_id).await
    }
}

// ============================================================================
// Cluster
// ============================================================================

/// How the pods of a [`Cluster`] are wired to each other.
#[derive(Clone, Copy)]
pub struct Wiring {
    /// Connect the pods over the loopback bus. Without it every pod keeps the
    /// default in-process bus.
    pub bus: bool,
    /// Share one presence store with this TTL and heartbeat interval.
    pub presence: Option<(Duration, Duration)>,
    /// Each pod's bus subject limit (0 = unlimited).
    pub max_bus_subjects: usize,
    /// Late-joiner state requests between pods (the router's default is on).
    pub state_sync: bool,
}

impl Wiring {
    /// Bus only: the cross-pod signal path with no presence, as in Phase 3.
    pub fn bus_only() -> Self {
        Self {
            bus: true,
            presence: None,
            max_bus_subjects: 0,
            state_sync: true,
        }
    }

    /// Bus and presence: cluster direct routing is active.
    pub fn direct(ttl: Duration, heartbeat: Duration) -> Self {
        Self {
            bus: true,
            presence: Some((ttl, heartbeat)),
            max_bus_subjects: 0,
            state_sync: true,
        }
    }

    /// Presence only: sessions are recorded but there is no bus to route on.
    pub fn presence_only(ttl: Duration, heartbeat: Duration) -> Self {
        Self {
            bus: false,
            presence: Some((ttl, heartbeat)),
            max_bus_subjects: 0,
            state_sync: true,
        }
    }
}

/// One served router of a [`Cluster`].
pub struct Pod {
    /// The pod id: the router's `pod_id()` and its name on the broker.
    pub id: String,
    /// The router itself, for its counters.
    pub router: Arc<Router>,
    /// The WebSocket server in front of it.
    pub server: TestRouter,
    /// This pod's connection to the shared store, if presence is wired.
    pub presence: Option<Arc<PodPresence>>,
}

impl Pod {
    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Take this pod out as a crash would: the store hears nothing more from
    /// it (no unregister, no heartbeat), then its connections are closed.
    /// Its mailbox interest stays on the broker, as a dead subscriber's does
    /// on a real bus until the server notices.
    pub fn kill(&mut self) {
        if let Some(ref presence) = self.presence {
            presence.cut();
        }
        self.server.stop();
        self.router.stop();
    }
}

/// N pods served on their own WebSocket ports, wired per [`Wiring`].
pub struct Cluster {
    pub broker: Arc<LoopbackBroker>,
    /// The shared store, for direct inspection. `None` without presence.
    pub store: Option<Arc<InMemoryPresence>>,
    pub pods: Vec<Pod>,
}

impl Cluster {
    pub async fn start(ids: &[&str], wiring: Wiring) -> Self {
        Self::start_with(ids, wiring, |_, router| router).await
    }

    /// Like [`start`](Self::start), with `build` applied to each pod's router
    /// (given its id) before it is wired and served, for builders such as
    /// `with_rules` that [`Wiring`] does not cover.
    pub async fn start_with(
        ids: &[&str],
        wiring: Wiring,
        build: impl Fn(&str, Router) -> Router,
    ) -> Self {
        let broker = LoopbackBroker::new();
        let store = wiring
            .presence
            .map(|(ttl, _)| Arc::new(InMemoryPresence::new(ttl)));

        let mut pods = Vec::with_capacity(ids.len());
        for id in ids {
            let mut router = build(id, Router::new(test_config()))
                .with_pod_id(*id)
                .with_bus_subject_limit(wiring.max_bus_subjects)
                .with_bus_state_sync(wiring.state_sync);
            if wiring.bus {
                let (bus, rx) = broker.pod(id);
                router = router.with_signal_bus(bus, rx);
            }
            let mut presence = None;
            if let (Some(store), Some((_, heartbeat))) = (&store, wiring.presence) {
                let link = PodPresence::new(Arc::clone(store));
                router = router
                    .with_presence(Arc::clone(&link) as Arc<dyn PresenceStore>)
                    .with_presence_heartbeat(heartbeat);
                presence = Some(link);
            }
            let router = Arc::new(router);
            let server = TestRouter::start_with_shared_router(Arc::clone(&router)).await;
            pods.push(Pod {
                id: id.to_string(),
                router,
                server,
                presence,
            });
        }

        Self {
            broker,
            store,
            pods,
        }
    }

    /// The pod with this id.
    pub fn pod(&self, id: &str) -> &Pod {
        self.pods
            .iter()
            .find(|pod| pod.id == id)
            .unwrap_or_else(|| panic!("no pod {id}"))
    }

    pub fn pod_mut(&mut self, id: &str) -> &mut Pod {
        self.pods
            .iter_mut()
            .find(|pod| pod.id == id)
            .unwrap_or_else(|| panic!("no pod {id}"))
    }

    /// The shared presence store. Panics if the cluster has none.
    pub fn store(&self) -> &Arc<InMemoryPresence> {
        self.store.as_ref().expect("cluster has no presence store")
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        // The test holds each router through an `Arc`, so ending the accept
        // loop alone would leave connection and background tasks running.
        for pod in &mut self.pods {
            pod.server.stop();
            pod.router.stop();
        }
    }
}
