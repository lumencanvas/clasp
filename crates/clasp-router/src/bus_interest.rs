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
//! The refcount mutation and the bus subscribe/unsubscribe are serialized under
//! one async lock held across the bus call. This is deliberate: a concurrent
//! "last unsubscribe" and "first subscribe" of the same subject (from two
//! sessions on different connection tasks) could otherwise reorder at the bus
//! and leave the pod subscribed-when-it-should-not-be or, worse, unsubscribed
//! while a live subscriber still wants the subject (a persistent missed
//! delivery, since nothing would re-subscribe). Serializing makes the
//! count transition and the bus op atomic, so "first" always pairs with
//! subscribe and "last" with unsubscribe in a consistent order. Subscribe and
//! unsubscribe are cold-path (not per-message), so the global lock is fine.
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
use std::sync::Arc;

use bytes::Bytes;
use clasp_core::address::Address;
use tokio::sync::Mutex;
use tracing::warn;

use clasp_bus::{publish_subject, subscribe_interest, BusResult, SignalBus, DEFAULT_SUBJECT_ROOT};

use crate::SessionId;

/// Interest bookkeeping, guarded by one lock so a count transition and its bus
/// call are atomic.
#[derive(Default)]
struct Interest {
    /// Number of live registrations needing each bus subject.
    counts: HashMap<String, usize>,
    /// The subjects each registration incremented, by session then
    /// subscription id. This is the only source for decrements.
    registrations: HashMap<SessionId, HashMap<u32, Vec<String>>>,
}

/// Owns the signal bus and the per-subject interest reference counts.
pub(crate) struct BusInterest {
    bus: Arc<dyn SignalBus>,
    root: String,
    interest: Mutex<Interest>,
    /// Most distinct bus subjects this pod subscribes to (0 = unlimited).
    max_subjects: std::sync::atomic::AtomicUsize,
    /// Whether a newly needed subject asks the other pods for the values
    /// under it (see [`crate::state_sync`]). On unless turned off.
    state_sync: std::sync::atomic::AtomicBool,
    /// Whether this pod has subscribed the state request and reply
    /// subjects, so it can answer requests and receive replies.
    state_sync_ready: Mutex<bool>,
    state_requests: Arc<crate::state_sync::StateRequests>,
}

impl BusInterest {
    pub(crate) fn new(bus: Arc<dyn SignalBus>) -> Self {
        Self {
            state_requests: crate::state_sync::StateRequests::new(
                Arc::clone(&bus),
                DEFAULT_SUBJECT_ROOT.to_string(),
            ),
            bus,
            root: DEFAULT_SUBJECT_ROOT.to_string(),
            interest: Mutex::new(Interest::default()),
            max_subjects: std::sync::atomic::AtomicUsize::new(0),
            state_sync: std::sync::atomic::AtomicBool::new(true),
            state_sync_ready: Mutex::new(false),
        }
    }

    /// Turn late-joiner state requests on or off (on by default).
    pub(crate) fn set_state_sync(&self, enabled: bool) {
        self.state_sync
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn state_sync_enabled(&self) -> bool {
        self.state_sync.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Subscribe the state request subject and this pod's reply subject,
    /// unless done already. Like the mailbox, they belong to the pod and are
    /// kept for the life of the router. Returns whether state sync is ready.
    pub(crate) async fn ensure_state_sync(&self, pod_id: &str) -> bool {
        if !self.is_active() || !self.state_sync_enabled() {
            return false;
        }
        let mut ready = self.state_sync_ready.lock().await;
        if *ready {
            return true;
        }
        let reply = clasp_bus::state_reply_subject(pod_id);
        for subject in [clasp_bus::STATE_REQUEST_SUBJECT, reply.as_str()] {
            if let Err(e) = self.bus.subscribe(subject).await {
                warn!(
                    "Signal bus subscribe to {} failed: {}. Pods that start to need a subject \
                     will not fetch its values from this pod, or this pod from them",
                    subject, e
                );
                return false;
            }
        }
        *ready = true;
        true
    }

    /// Cap the distinct bus subjects this pod subscribes to (0 = unlimited).
    pub(crate) fn set_max_subjects(&self, max: usize) {
        self.max_subjects
            .store(max, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn max_subjects(&self) -> usize {
        self.max_subjects.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the bus performs cross-pod work. When false (the in-process
    /// default), all interest and publish operations are skipped.
    pub(crate) fn is_active(&self) -> bool {
        !self.bus.is_local()
    }

    /// Publish a locally-originated encoded signal to the bus for other pods.
    /// The caller should gate on [`is_active`](Self::is_active) to avoid the
    /// payload copy on the in-process default path.
    pub(crate) async fn publish(&self, address: &str, encoded: Bytes) {
        if !self.is_active() {
            return;
        }
        let Ok(addr) = Address::parse(address) else {
            return;
        };
        let subject = publish_subject(&self.root, &addr);
        if let Err(e) = self.bus.publish(&subject, encoded).await {
            warn!("Signal bus publish to {} failed: {}", address, e);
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
        self.bus.publish(subject, payload).await
    }

    /// Register cross-pod interest for the local subscription `(session,
    /// sub_id)` with `pattern`, subscribing on the bus for any subject not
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
    /// limit. Always true on the in-process bus.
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
        let mut interest = self.interest.lock().await;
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
        let mut newly_held = Vec::new();
        for subject in &subjects {
            let count = interest.counts.entry(subject.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                match self.bus.subscribe(subject).await {
                    Ok(()) => newly_held.push(subject.clone()),
                    Err(e) => warn!("Signal bus subscribe to {} failed: {}", subject, e),
                }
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
            self.release(&mut interest, old).await;
        }
        if interest
            .registrations
            .get(session)
            .is_some_and(|subs| subs.is_empty())
        {
            interest.registrations.remove(session);
        }
        drop(interest);
        self.request_state(&newly_held).await;
        true
    }

    /// Ask the other pods for the values under subjects this pod has just
    /// started to receive. Until now no SET under them reached this pod, so
    /// its state holds only what its own clients wrote there.
    ///
    /// The request asks for everything a subject covers, not only the
    /// pattern that made the pod subscribe: a later pattern that maps to the
    /// same subject adds no new subject and so sends no request. Each request
    /// follows its subject's SUBSCRIBE on the same connection, so the bus has
    /// the subscription before any pod answers and no live write in between
    /// is missed.
    async fn request_state(&self, subjects: &[String]) {
        if subjects.is_empty() || !*self.state_sync_ready.lock().await {
            return;
        }
        for subject in subjects {
            self.state_requests.request(subject).await;
        }
    }

    /// Drop the cross-pod interest registered for `(session, sub_id)`,
    /// unsubscribing on the bus for any subject no longer needed. Does nothing
    /// if that key never registered.
    pub(crate) async fn remove(&self, session: &SessionId, sub_id: u32) {
        if !self.is_active() {
            return;
        }
        let mut interest = self.interest.lock().await;
        let Some(subs) = interest.registrations.get_mut(session) else {
            return;
        };
        let removed = subs.remove(&sub_id);
        if subs.is_empty() {
            interest.registrations.remove(session);
        }
        if let Some(subjects) = removed {
            self.release(&mut interest, subjects).await;
        }
    }

    /// Drop every registration held by `session` (disconnect, idle timeout).
    /// Does nothing for a session that never registered, such as an MQTT or
    /// OSC adapter session.
    pub(crate) async fn remove_session(&self, session: &SessionId) {
        if !self.is_active() {
            return;
        }
        let mut interest = self.interest.lock().await;
        let Some(subs) = interest.registrations.remove(session) else {
            return;
        };
        for (_, subjects) in subs {
            self.release(&mut interest, subjects).await;
        }
    }

    /// Number of live registrations across all sessions.
    #[cfg(test)]
    pub(crate) async fn registration_count(&self) -> usize {
        let interest = self.interest.lock().await;
        interest.registrations.values().map(|subs| subs.len()).sum()
    }

    /// Decrement the counts one registration took, unsubscribing subjects that
    /// reach zero. Only ever called with subjects read back out of
    /// `registrations`, so each count is present and positive.
    async fn release(&self, interest: &mut Interest, subjects: Vec<String>) {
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
                if let Err(e) = self.bus.unsubscribe(&subject).await {
                    warn!("Signal bus unsubscribe from {} failed: {}", subject, e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use clasp_bus::LocalSignalBus;
    use std::sync::Mutex as StdMutex;

    /// A bus that records subscribe/unsubscribe calls so the refcount logic can
    /// be asserted without a NATS server. `is_local` is false so interest is
    /// active.
    #[derive(Default)]
    struct RecordingBus {
        subscribed: StdMutex<Vec<String>>,
        unsubscribed: StdMutex<Vec<String>>,
    }

    #[async_trait]
    impl SignalBus for RecordingBus {
        async fn publish(&self, _subject: &str, _payload: Bytes) -> BusResult<()> {
            Ok(())
        }
        async fn subscribe(&self, subject: &str) -> BusResult<()> {
            self.subscribed.lock().unwrap().push(subject.to_string());
            Ok(())
        }
        async fn unsubscribe(&self, subject: &str) -> BusResult<()> {
            self.unsubscribed.lock().unwrap().push(subject.to_string());
            Ok(())
        }
        fn is_local(&self) -> bool {
            false
        }
    }

    fn sid(s: &str) -> SessionId {
        s.to_string()
    }

    fn room() -> Vec<String> {
        vec!["clasp.room.>".to_string(), "clasp.room".to_string()]
    }

    #[tokio::test]
    async fn refcounts_subscribe_and_unsubscribe_per_subject() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        // First subscriber to /room/** subscribes its subjects on the bus.
        // /room/** maps to [clasp.room.>, clasp.room].
        interest.add(&sid("a"), 1, "/room/**").await;
        assert_eq!(*bus.subscribed.lock().unwrap(), room());

        // A second local subscriber to the same pattern must NOT re-subscribe.
        interest.add(&sid("b"), 1, "/room/**").await;
        assert_eq!(
            bus.subscribed.lock().unwrap().len(),
            2,
            "no duplicate subscribe"
        );

        // Removing one of the two leaves the refcount positive: no unsubscribe.
        interest.remove(&sid("a"), 1).await;
        assert!(
            bus.unsubscribed.lock().unwrap().is_empty(),
            "still one subscriber"
        );

        // Removing the last unsubscribes both subjects.
        interest.remove(&sid("b"), 1).await;
        assert_eq!(*bus.unsubscribed.lock().unwrap(), room());
    }

    #[tokio::test]
    async fn overlapping_patterns_share_a_subject_refcount() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        // Two subscriptions of one session that map to the same wildcard
        // subject clasp.room.* share its refcount.
        interest.add(&sid("a"), 1, "/room/*").await; // -> clasp.room.*
        interest.add(&sid("a"), 2, "/room/*").await; // same subject, refcount 2
        assert_eq!(
            *bus.subscribed.lock().unwrap(),
            vec!["clasp.room.*".to_string()]
        );

        interest.remove(&sid("a"), 1).await;
        assert!(bus.unsubscribed.lock().unwrap().is_empty());
        interest.remove(&sid("a"), 2).await;
        assert_eq!(
            *bus.unsubscribed.lock().unwrap(),
            vec!["clasp.room.*".to_string()]
        );
    }

    /// Past the subject limit a pattern that needs a new subject is refused
    /// and changes nothing; patterns whose subjects the pod already holds
    /// still register, and a released subject makes room again.
    #[tokio::test]
    async fn the_subject_limit_refuses_only_new_subjects() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());
        interest.set_max_subjects(2);

        assert!(interest.add(&sid("a"), 1, "/room/*").await);
        assert!(interest.add(&sid("a"), 2, "/lights/*").await);
        assert!(
            !interest.add(&sid("a"), 3, "/audio/*").await,
            "a third subject"
        );
        assert!(
            interest.add(&sid("b"), 1, "/room/*").await,
            "a held subject"
        );
        assert_eq!(bus.subscribed.lock().unwrap().len(), 2);
        assert_eq!(interest.registration_count().await, 3);

        interest.remove(&sid("a"), 2).await;
        assert!(interest.add(&sid("a"), 3, "/audio/*").await, "room again");
    }

    /// The invariant behind the federation/MQTT/OSC fix: a release for a key
    /// that never registered must not touch counts owned by someone else.
    #[tokio::test]
    async fn release_without_registration_is_a_no_op() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        interest.add(&sid("client"), 1, "/room/**").await;

        // A session that subscribed in the trie without registering interest
        // (an adapter session) is torn down, by id and as a whole session.
        interest.remove(&sid("adapter"), 1).await;
        interest.remove_session(&sid("adapter")).await;
        // The client's own id under a different subscription id, and a repeat
        // of an already released registration, are no-ops too.
        interest.remove(&sid("client"), 2).await;
        assert!(bus.unsubscribed.lock().unwrap().is_empty());

        interest.remove(&sid("client"), 1).await;
        assert_eq!(*bus.unsubscribed.lock().unwrap(), room());
        interest.remove(&sid("client"), 1).await;
        interest.remove_session(&sid("client")).await;
        assert_eq!(bus.unsubscribed.lock().unwrap().len(), 2, "released once");

        // Nothing is left behind.
        let state = interest.interest.lock().await;
        assert!(state.counts.is_empty());
        assert!(state.registrations.is_empty());
    }

    #[tokio::test]
    async fn remove_session_releases_exactly_that_sessions_registrations() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        interest.add(&sid("a"), 1, "/room/**").await;
        interest.add(&sid("a"), 2, "/solo/x").await;
        interest.add(&sid("b"), 1, "/room/**").await;

        interest.remove_session(&sid("a")).await;
        assert_eq!(
            *bus.unsubscribed.lock().unwrap(),
            vec!["clasp.solo.x".to_string()],
            "/room/** is still held by b"
        );

        interest.remove_session(&sid("b")).await;
        let mut unsubscribed = bus.unsubscribed.lock().unwrap().clone();
        unsubscribed.sort();
        assert_eq!(
            unsubscribed,
            vec![
                "clasp.room".to_string(),
                "clasp.room.>".to_string(),
                "clasp.solo.x".to_string()
            ]
        );
    }

    /// Reusing a subscription id with a new pattern releases the old pattern.
    /// Re-adding the same pattern must not drop and re-subscribe the subject.
    #[tokio::test]
    async fn re_adding_a_key_releases_the_registration_it_replaces() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        interest.add(&sid("a"), 1, "/room/**").await;
        interest.add(&sid("a"), 1, "/room/**").await;
        assert_eq!(*bus.subscribed.lock().unwrap(), room());
        assert!(bus.unsubscribed.lock().unwrap().is_empty());

        interest.add(&sid("a"), 1, "/solo/x").await;
        assert_eq!(*bus.unsubscribed.lock().unwrap(), room());

        interest.remove(&sid("a"), 1).await;
        let state = interest.interest.lock().await;
        assert!(state.counts.is_empty());
        assert!(state.registrations.is_empty());
    }

    #[tokio::test]
    async fn local_bus_is_inactive_and_does_nothing() {
        let interest = BusInterest::new(Arc::new(LocalSignalBus::new()));
        assert!(!interest.is_active());
        // No panic, no work.
        interest.add(&sid("a"), 1, "/room/**").await;
        interest.remove(&sid("a"), 1).await;
        interest.remove_session(&sid("a")).await;
        interest.publish("/room/1", Bytes::from_static(b"x")).await;
        assert!(interest.interest.lock().await.registrations.is_empty());
    }
}
