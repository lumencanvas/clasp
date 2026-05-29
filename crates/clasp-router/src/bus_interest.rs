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

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use clasp_core::address::Address;
use tokio::sync::Mutex;
use tracing::warn;

use clasp_bus::{publish_subject, subscribe_interest, SignalBus, DEFAULT_SUBJECT_ROOT};

/// Owns the signal bus and the per-subject interest reference counts.
pub(crate) struct BusInterest {
    bus: Arc<dyn SignalBus>,
    root: String,
    counts: Mutex<HashMap<String, usize>>,
}

impl BusInterest {
    pub(crate) fn new(bus: Arc<dyn SignalBus>) -> Self {
        Self {
            bus,
            root: DEFAULT_SUBJECT_ROOT.to_string(),
            counts: Mutex::new(HashMap::new()),
        }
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

    /// Register cross-pod interest for a newly added local subscription
    /// `pattern`, subscribing on the bus for any subject not already covered.
    pub(crate) async fn add_pattern(&self, pattern: &str) {
        if !self.is_active() {
            return;
        }
        let Ok(addr) = Address::parse(pattern) else {
            return;
        };
        let subjects = subscribe_interest(&self.root, &addr).subjects;
        let mut counts = self.counts.lock().await;
        for subject in subjects {
            let count = counts.entry(subject.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                if let Err(e) = self.bus.subscribe(&subject).await {
                    warn!("Signal bus subscribe to {} failed: {}", subject, e);
                }
            }
        }
    }

    /// Drop cross-pod interest for a removed local subscription `pattern`,
    /// unsubscribing on the bus for any subject no longer needed.
    pub(crate) async fn remove_pattern(&self, pattern: &str) {
        if !self.is_active() {
            return;
        }
        let Ok(addr) = Address::parse(pattern) else {
            return;
        };
        let subjects = subscribe_interest(&self.root, &addr).subjects;
        let mut counts = self.counts.lock().await;
        for subject in subjects {
            let last = match counts.get_mut(&subject) {
                Some(count) => {
                    *count -= 1;
                    if *count == 0 {
                        counts.remove(&subject);
                        true
                    } else {
                        false
                    }
                }
                None => false,
            };
            if last {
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
    use clasp_bus::{BusResult, LocalSignalBus};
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

    #[tokio::test]
    async fn refcounts_subscribe_and_unsubscribe_per_subject() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        // First subscriber to /room/** subscribes its subjects on the bus.
        // /room/** maps to [clasp.room.>, clasp.room].
        interest.add_pattern("/room/**").await;
        assert_eq!(
            *bus.subscribed.lock().unwrap(),
            vec!["clasp.room.>".to_string(), "clasp.room".to_string()]
        );

        // A second local subscriber to the same pattern must NOT re-subscribe.
        interest.add_pattern("/room/**").await;
        assert_eq!(
            bus.subscribed.lock().unwrap().len(),
            2,
            "no duplicate subscribe"
        );

        // Removing one of the two leaves the refcount positive: no unsubscribe.
        interest.remove_pattern("/room/**").await;
        assert!(
            bus.unsubscribed.lock().unwrap().is_empty(),
            "still one subscriber"
        );

        // Removing the last unsubscribes both subjects.
        interest.remove_pattern("/room/**").await;
        assert_eq!(
            *bus.unsubscribed.lock().unwrap(),
            vec!["clasp.room.>".to_string(), "clasp.room".to_string()]
        );
    }

    #[tokio::test]
    async fn overlapping_patterns_share_a_subject_refcount() {
        let bus = Arc::new(RecordingBus::default());
        let interest = BusInterest::new(bus.clone());

        // Two different patterns that both map to the wildcard subject
        // clasp.room.* (one segment): /room/* and /room/* again via a distinct
        // local subscription. Use /room/* and /room/* -> same subject.
        interest.add_pattern("/room/*").await; // -> clasp.room.*
        interest.add_pattern("/room/*").await; // same subject, refcount 2
        assert_eq!(
            *bus.subscribed.lock().unwrap(),
            vec!["clasp.room.*".to_string()]
        );

        interest.remove_pattern("/room/*").await;
        assert!(bus.unsubscribed.lock().unwrap().is_empty());
        interest.remove_pattern("/room/*").await;
        assert_eq!(
            *bus.unsubscribed.lock().unwrap(),
            vec!["clasp.room.*".to_string()]
        );
    }

    #[tokio::test]
    async fn local_bus_is_inactive_and_does_nothing() {
        let interest = BusInterest::new(Arc::new(LocalSignalBus::new()));
        assert!(!interest.is_active());
        // No panic, no work.
        interest.add_pattern("/room/**").await;
        interest.remove_pattern("/room/**").await;
        interest.publish("/room/1", Bytes::from_static(b"x")).await;
    }
}
