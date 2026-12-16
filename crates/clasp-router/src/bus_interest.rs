//! Cross-pod subject-interest management for the signal bus.
//!
//! A pod must subscribe on the bus to exactly the NATS subjects covering its
//! local subscriptions, so it receives (and only receives) the cross-pod
//! signals its clients want. Multiple local subscriptions can map to the same
//! subject, so interest is reference-counted: the pod subscribes when the first
//! local subscription needs a subject and unsubscribes when the last one goes
//! away (on UNSUBSCRIBE or disconnect). Without the unsubscribe-on-last, a pod
//! would leak bus subscriptions as clients churn.
//!
//! A count transition and the bus call it needs are made in one order. The
//! counts change under a short lock that is never held across I/O, and each
//! transition queues its bus call (subscribe on the first, unsubscribe on the
//! last) while still holding it. One worker task makes the queued calls in
//! that order. So a concurrent "last unsubscribe" and "first subscribe" of the
//! same subject (from two sessions on different connection tasks) reach the
//! bus in the order their counts changed, and the pod never ends unsubscribed
//! from a subject a live subscriber wants. A slow or unreachable NATS server
//! delays only the worker: SUBSCRIBE, UNSUBSCRIBE and disconnects on the pod
//! never wait for it.
//!
//! When the bus reconnects after an outage the pod subscribes every subject
//! it holds again (a no-op where the client kept the subscription) and asks
//! the other pods for their values, since writes published meanwhile never
//! reached it.
//!
//! Every count is owned by the registration that took it. Interest is recorded
//! per `(session, subscription id)` together with the exact subjects it
//! incremented, and a release looks that record up instead of recomputing
//! subjects from a pattern string. A release for a key that never registered is
//! a no-op. This matters because the subscription trie and the session map are
//! shared with paths that do not register interest (the MQTT and OSC adapters
//! add subscriptions directly), and their sessions go through the same
//! teardown and idle sweep as ordinary clients. If a release were keyed only by
//! pattern, tearing down such a session would decrement a count held by an
//! ordinary client with the same pattern and could unsubscribe a subject that
//! client still needs.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_core::address::Address;
use tokio::sync::{mpsc, Mutex};
use tracing::{debug, warn};

use clasp_bus::{
    publish_subject, subscribe_interest, BusResult, PodBeat, SignalBus, DEFAULT_SUBJECT_ROOT,
    POD_BEAT_SUBJECT,
};

use crate::SessionId;

/// How often the pod checks whether the bus has reconnected.
const RESYNC_CHECK: Duration = Duration::from_secs(1);

/// Interest bookkeeping, guarded by one lock so a count transition and the
/// queueing of its bus call happen together.
#[derive(Default)]
struct Interest {
    /// Number of live registrations needing each bus subject.
    counts: HashMap<String, usize>,
    /// The subjects each registration incremented, by session then
    /// subscription id. This is the only source for decrements.
    registrations: HashMap<SessionId, HashMap<u32, Vec<String>>>,
}

/// A bus call for the worker, in the order the counts changed.
enum BusOp {
    /// Subscribe `subject`; then, if `fetch`, ask the other pods for its
    /// values.
    Subscribe {
        subject: String,
        fetch: bool,
    },
    Unsubscribe(String),
    /// Answered once every call queued before it is made.
    #[cfg(test)]
    Settled(tokio::sync::oneshot::Sender<()>),
}

/// Owns the signal bus and the per-subject interest reference counts.
pub(crate) struct BusInterest {
    bus: Arc<dyn SignalBus>,
    root: String,
    interest: parking_lot::Mutex<Interest>,
    ops: mpsc::UnboundedSender<BusOp>,
    /// The worker's end of `ops`, taken when the worker starts on the first
    /// call (so a router can be built outside a runtime).
    ops_rx: parking_lot::Mutex<Option<mpsc::UnboundedReceiver<BusOp>>>,
    worker: OnceLock<()>,
    /// Most distinct bus subjects this pod subscribes to (0 = unlimited).
    max_subjects: AtomicUsize,
    /// Whether a newly needed subject asks the other pods for the values
    /// under it (see [`crate::state_sync`]). On unless turned off.
    state_sync: AtomicBool,
    /// Serializes subscribing the state request and reply subjects.
    state_sync_setup: Mutex<()>,
    /// Whether this pod has subscribed the state request and reply
    /// subjects, so it can answer requests and receive replies.
    state_sync_ready: Arc<AtomicBool>,
    state_requests: Arc<crate::state_sync::StateRequests>,
    /// Permits for answering other pods' state requests.
    answer_permits: Arc<tokio::sync::Semaphore>,
    /// Which other pods are alive, from their beats and state-sync traffic.
    liveness: crate::state_sync::liveness::PodLiveness,
    /// The param buckets, while the router serves with them: written back
    /// to on [`publish`](Self::publish), read on a fetch. Each serve run
    /// puts in a store of its own.
    #[cfg(feature = "nats")]
    param_store: Arc<parking_lot::RwLock<Option<Arc<crate::param_store::ParamStore>>>>,
}

impl BusInterest {
    pub(crate) fn new(bus: Arc<dyn SignalBus>) -> Self {
        let (ops, ops_rx) = mpsc::unbounded_channel();
        Self {
            state_requests: crate::state_sync::StateRequests::new(
                Arc::clone(&bus),
                DEFAULT_SUBJECT_ROOT.to_string(),
            ),
            bus,
            root: DEFAULT_SUBJECT_ROOT.to_string(),
            interest: parking_lot::Mutex::new(Interest::default()),
            ops,
            ops_rx: parking_lot::Mutex::new(Some(ops_rx)),
            worker: OnceLock::new(),
            max_subjects: AtomicUsize::new(0),
            state_sync: AtomicBool::new(true),
            state_sync_setup: Mutex::new(()),
            state_sync_ready: Arc::new(AtomicBool::new(false)),
            answer_permits: Arc::new(tokio::sync::Semaphore::new(
                crate::state_sync::MAX_CONCURRENT_ANSWERS,
            )),
            liveness: Default::default(),
            #[cfg(feature = "nats")]
            param_store: Default::default(),
        }
    }

    /// The subject root addresses map under.
    #[cfg(feature = "nats")]
    pub(crate) fn root(&self) -> &str {
        &self.root
    }

    /// Use the param buckets through `store` from now on, in place of the
    /// store of an earlier serve run. Called at serve time, before any
    /// subject is subscribed.
    #[cfg(feature = "nats")]
    pub(crate) fn set_param_store(&self, store: Arc<crate::param_store::ParamStore>) {
        *self.param_store.write() = Some(store);
    }

    /// The param buckets, if the router serves with them.
    #[cfg(feature = "nats")]
    pub(crate) fn param_store(&self) -> Option<Arc<crate::param_store::ParamStore>> {
        self.param_store.read().clone()
    }

    /// Turn late-joiner state requests on or off (on by default).
    pub(crate) fn set_state_sync(&self, enabled: bool) {
        self.state_sync.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn state_sync_enabled(&self) -> bool {
        self.state_sync.load(Ordering::Relaxed)
    }

    /// Subscribe the state request subject, this pod's reply subject and the
    /// pod beat subject, unless done already, then say this pod is alive.
    /// Like the mailbox, they belong to the pod and are kept for the life of
    /// the router. Returns whether state sync is ready.
    pub(crate) async fn ensure_state_sync(&self, pod_id: &str) -> bool {
        if !self.is_active() || !self.state_sync_enabled() {
            return false;
        }
        let _setup = self.state_sync_setup.lock().await;
        if self.state_sync_ready.load(Ordering::Acquire) {
            return true;
        }
        let reply = clasp_bus::state_reply_subject(pod_id);
        for subject in [
            clasp_bus::STATE_REQUEST_SUBJECT,
            reply.as_str(),
            POD_BEAT_SUBJECT,
        ] {
            if let Err(e) = self.bus.subscribe(subject).await {
                warn!(
                    "Signal bus subscribe to {} failed: {}. Pods that start to need a subject \
                     will not fetch its values from this pod, or this pod from them",
                    subject, e
                );
                return false;
            }
        }
        self.state_sync_ready.store(true, Ordering::Release);
        self.publish_beat(PodBeat::Alive).await;
        true
    }

    /// Which other pods are alive.
    pub(crate) fn liveness(&self) -> &crate::state_sync::liveness::PodLiveness {
        &self.liveness
    }

    /// Tell the other pods this pod is alive, or leaving. Only once state
    /// sync is ready: a pod that answers no requests must not claim values.
    pub(crate) async fn publish_beat(&self, beat: PodBeat) {
        if !self.state_sync_ready.load(Ordering::Acquire) {
            return;
        }
        if let Err(e) = self.publish_subject(POD_BEAT_SUBJECT, beat.encode()).await {
            debug!("Pod beat failed: {}", e);
        }
    }

    /// Take the pods not heard from lately as gone, and ask again for what
    /// they may have held.
    pub(crate) fn expire_pods(&self, now: Instant) {
        for (pod, last) in self.liveness.expire(now) {
            debug!("Pod {} not heard from since {:?}; taken as gone", pod, last);
            self.refetch_since(last);
        }
    }

    /// Ask the other pods again for each subject this pod still holds that
    /// it requested at or after `since`. Used when a pod is taken as gone:
    /// the others left its values to it, and it never answered.
    pub(crate) fn refetch_since(&self, since: Instant) {
        let subjects = self.state_requests.sent_since(since);
        let interest = self.interest.lock();
        for subject in subjects {
            if interest.counts.contains_key(&subject) {
                self.queue(BusOp::Subscribe {
                    subject,
                    fetch: true,
                });
            }
        }
    }

    /// Cap the distinct bus subjects this pod subscribes to (0 = unlimited).
    pub(crate) fn set_max_subjects(&self, max: usize) {
        self.max_subjects.store(max, Ordering::Relaxed);
    }

    pub(crate) fn max_subjects(&self) -> usize {
        self.max_subjects.load(Ordering::Relaxed)
    }

    /// Whether the bus performs cross-pod work. When false (the in-process
    /// default), all interest and publish operations are skipped.
    pub(crate) fn is_active(&self) -> bool {
        !self.bus.is_local()
    }

    /// Permits for answering other pods' state requests (see
    /// [`crate::state_sync::MAX_CONCURRENT_ANSWERS`]).
    pub(crate) fn answer_permits(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.answer_permits
    }

    /// The bus connection's health and how many bus subjects this pod
    /// holds, or `None` for the in-process bus.
    #[cfg(any(feature = "metrics", test))]
    pub(crate) fn health(&self) -> Option<(clasp_bus::BusHealth, usize)> {
        if self.bus.is_local() {
            return None;
        }
        let subjects = self.interest.lock().counts.len();
        Some((self.bus.health(), subjects))
    }

    /// Publish a locally-originated encoded signal to the bus for other pods.
    /// The caller should gate on [`is_active`](Self::is_active) to avoid the
    /// payload copy on the in-process default path. A refused publish is
    /// logged by the bus.
    pub(crate) async fn publish(&self, address: &str, encoded: Bytes) {
        if !self.is_active() {
            return;
        }
        let Ok(addr) = Address::parse(address) else {
            return;
        };
        let subject = publish_subject(&self.root, &addr);
        #[cfg(feature = "nats")]
        if let Some(store) = self.param_store.read().as_ref() {
            store.queue(&encoded);
        }
        let bytes = encoded.len();
        let published = self.bus.publish(&subject, encoded).await;
        crate::telemetry::bus_published(published.is_ok(), bytes);
        if let Err(e) = published {
            debug!("Signal bus publish to {} failed: {}", address, e);
        }
    }

    /// Subscribe a raw bus subject, outside the interest reference counts.
    ///
    /// For subjects the pod itself owns and never releases, such as its
    /// direct-delivery mailbox. Address-derived subjects must go through
    /// [`add`](Self::add) so they are counted and released. The two cannot
    /// collide: every address subject starts with the address root token and
    /// a mailbox subject does not.
    pub(crate) async fn subscribe_subject(&self, subject: &str) -> BusResult<()> {
        self.bus.subscribe(subject).await
    }

    /// Publish an already-built payload to a raw bus subject. The counterpart
    /// of [`subscribe_subject`](Self::subscribe_subject): the caller names the
    /// subject, no address mapping is applied, and the error is returned so
    /// the caller can tell its client the frame was not handed over.
    pub(crate) async fn publish_subject(&self, subject: &str, payload: Bytes) -> BusResult<()> {
        let bytes = payload.len();
        let published = self.bus.publish(subject, payload).await;
        crate::telemetry::bus_published(published.is_ok(), bytes);
        published
    }

    /// Register cross-pod interest for the local subscription `(session,
    /// sub_id)` with `pattern`, queueing a bus subscribe for any subject not
    /// already covered.
    ///
    /// If that key already holds a registration (the session reused the
    /// subscription id with a new pattern), the old one is released as part of
    /// the same call, so the caller never has to pair a displaced subscription
    /// by hand. The new subjects are taken before the old ones are released so
    /// a subject common to both is never dropped and re-subscribed.
    ///
    /// Returns false, changing nothing, if the pattern needs subjects this
    /// pod does not subscribe to yet and they would take it past its subject
    /// limit. Always true on the in-process bus. Never waits for the bus.
    pub(crate) async fn add(&self, session: &SessionId, sub_id: u32, pattern: &str) -> bool {
        if !self.is_active() {
            return true;
        }
        let subjects = match Address::parse(pattern) {
            Ok(addr) => subscribe_interest(&self.root, &addr).subjects,
            // Not a valid pattern: nothing to subscribe, but still release any
            // registration it replaces.
            Err(_) => Vec::new(),
        };
        let mut interest = self.interest.lock();
        let max = self.max_subjects();
        if max > 0 {
            let mut new: Vec<&String> = subjects
                .iter()
                .filter(|s| !interest.counts.contains_key(*s))
                .collect();
            new.dedup();
            if !new.is_empty() && interest.counts.len() + new.len() > max {
                warn!(
                    "Bus subject limit reached ({} of {}), refusing {}",
                    interest.counts.len(),
                    max,
                    pattern
                );
                return false;
            }
        }
        for subject in &subjects {
            let count = interest.counts.entry(subject.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                // Until now no SET under it reached this pod, so its state
                // holds only what its own clients wrote there.
                self.queue(BusOp::Subscribe {
                    subject: subject.clone(),
                    fetch: true,
                });
            }
        }
        let displaced = if subjects.is_empty() {
            interest
                .registrations
                .get_mut(session)
                .and_then(|subs| subs.remove(&sub_id))
        } else {
            interest
                .registrations
                .entry(session.clone())
                .or_default()
                .insert(sub_id, subjects)
        };
        if let Some(old) = displaced {
            self.release(&mut interest, old);
        }
        if interest
            .registrations
            .get(session)
            .is_some_and(|subs| subs.is_empty())
        {
            interest.registrations.remove(session);
        }
        true
    }

    /// Drop the cross-pod interest registered for `(session, sub_id)`,
    /// queueing a bus unsubscribe for any subject no longer needed. Does
    /// nothing if that key never registered. Never waits for the bus.
    pub(crate) async fn remove(&self, session: &SessionId, sub_id: u32) {
        if !self.is_active() {
            return;
        }
        let mut interest = self.interest.lock();
        let Some(subs) = interest.registrations.get_mut(session) else {
            return;
        };
        let removed = subs.remove(&sub_id);
        if subs.is_empty() {
            interest.registrations.remove(session);
        }
        if let Some(subjects) = removed {
            self.release(&mut interest, subjects);
        }
    }

    /// Drop every registration held by `session` (disconnect, idle timeout).
    /// Does nothing for a session that never registered, such as an MQTT or
    /// OSC adapter session. Never waits for the bus.
    pub(crate) async fn remove_session(&self, session: &SessionId) {
        if !self.is_active() {
            return;
        }
        let mut interest = self.interest.lock();
        let Some(subs) = interest.registrations.remove(session) else {
            return;
        };
        for (_, subjects) in subs {
            self.release(&mut interest, subjects);
        }
    }

    /// Subscribe every held subject again and fetch its values from the
    /// other pods: after the bus reconnects, writes published while it was
    /// away never reached this pod. Subscribing again is a no-op where the
    /// client kept the subscription, and retries one that failed.
    pub(crate) fn resync(&self) {
        let interest = self.interest.lock();
        for subject in interest.counts.keys() {
            self.queue(BusOp::Subscribe {
                subject: subject.clone(),
                fetch: true,
            });
        }
    }

    /// Number of live registrations across all sessions.
    #[cfg(test)]
    pub(crate) async fn registration_count(&self) -> usize {
        let interest = self.interest.lock();
        interest.registrations.values().map(|subs| subs.len()).sum()
    }

    /// Wait until the worker has made every bus call queued so far.
    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        if !self.is_active() {
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.queue(BusOp::Settled(tx));
        let _ = rx.await;
    }

    /// Decrement the counts one registration took, queueing an unsubscribe
    /// for subjects that reach zero. Only ever called with subjects read back
    /// out of `registrations`, so each count is present and positive.
    fn release(&self, interest: &mut Interest, subjects: Vec<String>) {
        for subject in subjects {
            let last = match interest.counts.get_mut(&subject) {
                Some(count) => {
                    *count = count.saturating_sub(1);
                    *count == 0
                }
                None => false,
            };
            if last {
                interest.counts.remove(&subject);
                self.queue(BusOp::Unsubscribe(subject));
            }
        }
    }

    /// Hand `op` to the worker, starting it on first use.
    fn queue(&self, op: BusOp) {
        self.worker.get_or_init(|| self.start_worker());
        let _ = self.ops.send(op);
    }

    fn start_worker(&self) {
        let Some(mut ops) = self.ops_rx.lock().take() else {
            return;
        };
        let bus = Arc::clone(&self.bus);
        let requests = Arc::clone(&self.state_requests);
        let ready = Arc::clone(&self.state_sync_ready);
        #[cfg(feature = "nats")]
        let param_store = Arc::clone(&self.param_store);
        tokio::spawn(async move {
            while let Some(op) = ops.recv().await {
                match op {
                    BusOp::Subscribe { subject, fetch } => {
                        if let Err(e) = bus.subscribe(&subject).await {
                            warn!("Signal bus subscribe to {} failed: {}", subject, e);
                            continue;
                        }
                        // The request follows the SUBSCRIBE on the same
                        // connection, so the bus has the subscription before
                        // any pod answers and no live write in between is
                        // missed.
                        #[cfg(feature = "nats")]
                        {
                            let store = param_store.read().clone().filter(|_| fetch);
                            if let Some(store) = store {
                                // The buckets hold every value, so there is
                                // no one to ask. The fetch runs off the
                                // worker: a scan can take a while and other
                                // subscribes should not wait.
                                store.fetch(subject);
                                continue;
                            }
                        }
                        if fetch && ready.load(Ordering::Acquire) {
                            requests.request(&subject).await;
                        }
                    }
                    BusOp::Unsubscribe(subject) => {
                        if let Err(e) = bus.unsubscribe(&subject).await {
                            warn!("Signal bus unsubscribe from {} failed: {}", subject, e);
                        }
                    }
                    #[cfg(test)]
                    BusOp::Settled(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
    }
}

/// Watch `interest`'s bus for reconnects and resync after each, publish this
/// pod's beat and take silent pods as gone, until `shutdown` changes; then
/// say this pod is leaving. `alive` is held for the life of the task.
pub(crate) fn spawn_resync<G: Send + 'static>(
    interest: Arc<BusInterest>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    alive: G,
) {
    let mut seen = interest.bus.reconnects();
    tokio::spawn(async move {
        let _alive = alive;
        let mut tick = tokio::time::interval(RESYNC_CHECK);
        let mut next_beat = Instant::now() + crate::state_sync::liveness::BEAT_INTERVAL;
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = tick.tick() => {}
            }
            let now = interest.bus.reconnects();
            if now != seen {
                seen = now;
                warn!("Signal bus reconnected; fetching held subjects again");
                interest.resync();
            }
            let now = Instant::now();
            if now >= next_beat {
                next_beat = now + crate::state_sync::liveness::BEAT_INTERVAL;
                interest.publish_beat(PodBeat::Alive).await;
            }
            interest.expire_pods(now);
        }
        interest.publish_beat(PodBeat::Leaving).await;
    });
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod health_tests;
