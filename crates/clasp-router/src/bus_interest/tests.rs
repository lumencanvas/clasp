//! Tests for cross-pod interest bookkeeping.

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
    vec!["clasp.room.>".to_string()]
}

#[tokio::test]
async fn refcounts_subscribe_and_unsubscribe_per_subject() {
    let bus = Arc::new(RecordingBus::default());
    let interest = BusInterest::new(bus.clone());

    // First subscriber to /room/** subscribes its subject on the bus.
    // /room/** maps to clasp.room.> (one or more segments past /room).
    interest.add(&sid("a"), 1, "/room/**").await;
    interest.settled().await;
    assert_eq!(*bus.subscribed.lock().unwrap(), room());

    // A second local subscriber to the same pattern must NOT re-subscribe.
    interest.add(&sid("b"), 1, "/room/**").await;
    interest.settled().await;
    assert_eq!(
        bus.subscribed.lock().unwrap().len(),
        1,
        "no duplicate subscribe"
    );

    // Removing one of the two leaves the refcount positive: no unsubscribe.
    interest.remove(&sid("a"), 1).await;
    interest.settled().await;
    assert!(
        bus.unsubscribed.lock().unwrap().is_empty(),
        "still one subscriber"
    );

    // Removing the last unsubscribes the subject.
    interest.remove(&sid("b"), 1).await;
    interest.settled().await;
    assert_eq!(*bus.unsubscribed.lock().unwrap(), room());
}

#[tokio::test]
async fn overlapping_patterns_share_a_subject_refcount() {
    let bus = Arc::new(RecordingBus::default());
    let interest = BusInterest::new(bus.clone());

    // Two subscriptions of one session that map to the same wildcard
    // subject clasp.room.* share its refcount.
    interest.add(&sid("a"), 1, "/room/*").await;
    interest.settled().await; // -> clasp.room.*
    interest.add(&sid("a"), 2, "/room/*").await;
    interest.settled().await; // same subject, refcount 2
    assert_eq!(
        *bus.subscribed.lock().unwrap(),
        vec!["clasp.room.*".to_string()]
    );

    interest.remove(&sid("a"), 1).await;
    interest.settled().await;
    assert!(bus.unsubscribed.lock().unwrap().is_empty());
    interest.remove(&sid("a"), 2).await;
    interest.settled().await;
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
    interest.settled().await;
    assert_eq!(bus.subscribed.lock().unwrap().len(), 2);
    assert_eq!(interest.registration_count().await, 3);

    interest.remove(&sid("a"), 2).await;
    interest.settled().await;
    assert!(interest.add(&sid("a"), 3, "/audio/*").await, "room again");
}

/// The invariant behind the federation/MQTT/OSC fix: a release for a key
/// that never registered must not touch counts owned by someone else.
#[tokio::test]
async fn release_without_registration_is_a_no_op() {
    let bus = Arc::new(RecordingBus::default());
    let interest = BusInterest::new(bus.clone());

    interest.add(&sid("client"), 1, "/room/**").await;
    interest.settled().await;

    // A session that subscribed in the trie without registering interest
    // (an adapter session) is torn down, by id and as a whole session.
    interest.remove(&sid("adapter"), 1).await;
    interest.settled().await;
    interest.remove_session(&sid("adapter")).await;
    interest.settled().await;
    // The client's own id under a different subscription id, and a repeat
    // of an already released registration, are no-ops too.
    interest.remove(&sid("client"), 2).await;
    interest.settled().await;
    assert!(bus.unsubscribed.lock().unwrap().is_empty());

    interest.remove(&sid("client"), 1).await;
    interest.settled().await;
    assert_eq!(*bus.unsubscribed.lock().unwrap(), room());
    interest.remove(&sid("client"), 1).await;
    interest.settled().await;
    interest.remove_session(&sid("client")).await;
    interest.settled().await;
    assert_eq!(bus.unsubscribed.lock().unwrap().len(), 1, "released once");

    // Nothing is left behind.
    let state = interest.interest.lock();
    assert!(state.counts.is_empty());
    assert!(state.registrations.is_empty());
}

#[tokio::test]
async fn remove_session_releases_exactly_that_sessions_registrations() {
    let bus = Arc::new(RecordingBus::default());
    let interest = BusInterest::new(bus.clone());

    interest.add(&sid("a"), 1, "/room/**").await;
    interest.settled().await;
    interest.add(&sid("a"), 2, "/solo/x").await;
    interest.settled().await;
    interest.add(&sid("b"), 1, "/room/**").await;
    interest.settled().await;

    interest.remove_session(&sid("a")).await;
    interest.settled().await;
    assert_eq!(
        *bus.unsubscribed.lock().unwrap(),
        vec!["clasp.solo.x".to_string()],
        "/room/** is still held by b"
    );

    interest.remove_session(&sid("b")).await;
    interest.settled().await;
    let mut unsubscribed = bus.unsubscribed.lock().unwrap().clone();
    unsubscribed.sort();
    assert_eq!(
        unsubscribed,
        vec!["clasp.room.>".to_string(), "clasp.solo.x".to_string()]
    );
}

/// Reusing a subscription id with a new pattern releases the old pattern.
/// Re-adding the same pattern must not drop and re-subscribe the subject.
#[tokio::test]
async fn re_adding_a_key_releases_the_registration_it_replaces() {
    let bus = Arc::new(RecordingBus::default());
    let interest = BusInterest::new(bus.clone());

    interest.add(&sid("a"), 1, "/room/**").await;
    interest.settled().await;
    interest.add(&sid("a"), 1, "/room/**").await;
    interest.settled().await;
    assert_eq!(*bus.subscribed.lock().unwrap(), room());
    assert!(bus.unsubscribed.lock().unwrap().is_empty());

    interest.add(&sid("a"), 1, "/solo/x").await;
    interest.settled().await;
    assert_eq!(*bus.unsubscribed.lock().unwrap(), room());

    interest.remove(&sid("a"), 1).await;
    interest.settled().await;
    let state = interest.interest.lock();
    assert!(state.counts.is_empty());
    assert!(state.registrations.is_empty());
}

#[tokio::test]
async fn local_bus_is_inactive_and_does_nothing() {
    let interest = BusInterest::new(Arc::new(LocalSignalBus::new()));
    assert!(!interest.is_active());
    // No panic, no work.
    interest.add(&sid("a"), 1, "/room/**").await;
    interest.settled().await;
    interest.remove(&sid("a"), 1).await;
    interest.settled().await;
    interest.remove_session(&sid("a")).await;
    interest.settled().await;
    interest.publish("/room/1", Bytes::from_static(b"x")).await;
    assert!(interest.interest.lock().registrations.is_empty());
}

/// A bus whose subscribe never returns, as when the NATS server is
/// unreachable and the client's buffer is full.
struct StalledBus {
    subscribes: std::sync::atomic::AtomicUsize,
    reconnects: std::sync::atomic::AtomicU64,
    stall: bool,
}

#[async_trait]
impl SignalBus for StalledBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> BusResult<()> {
        Ok(())
    }
    async fn subscribe(&self, _subject: &str) -> BusResult<()> {
        self.subscribes.fetch_add(1, Ordering::SeqCst);
        if self.stall {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
    async fn unsubscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
    fn reconnects(&self) -> u64 {
        self.reconnects.load(Ordering::SeqCst)
    }
}

fn stalled(stall: bool) -> Arc<StalledBus> {
    Arc::new(StalledBus {
        subscribes: Default::default(),
        reconnects: Default::default(),
        stall,
    })
}

/// While the bus hangs on a subscribe, other sessions still subscribe,
/// unsubscribe and disconnect: no interest call waits on bus I/O.
#[tokio::test]
async fn a_stalled_bus_holds_up_no_session() {
    let bus = stalled(true);
    let interest = BusInterest::new(bus.clone());
    let all = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        assert!(interest.add(&sid("a"), 1, "/room/*").await);
        assert!(interest.add(&sid("b"), 1, "/lights/*").await);
        interest.remove(&sid("a"), 1).await;
        interest.remove_session(&sid("b")).await;
    })
    .await;
    assert!(all.is_ok(), "an interest call waited on the bus");
    assert_eq!(interest.registration_count().await, 0);
}

/// After the bus reconnects, every held subject is subscribed again.
#[tokio::test]
async fn a_reconnect_subscribes_every_held_subject_again() {
    let bus = stalled(false);
    let interest = Arc::new(BusInterest::new(bus.clone()));
    interest.add(&sid("a"), 1, "/room/*").await;
    interest.add(&sid("a"), 2, "/lights/*").await;
    interest.add(&sid("b"), 1, "/gone/*").await;
    interest.remove_session(&sid("b")).await;
    interest.settled().await;
    assert_eq!(bus.subscribes.load(Ordering::SeqCst), 3);

    let (stop, shutdown) = tokio::sync::watch::channel(false);
    spawn_resync(Arc::clone(&interest), shutdown, ());
    bus.reconnects.store(1, Ordering::SeqCst);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while bus.subscribes.load(Ordering::SeqCst) < 5 {
        assert!(tokio::time::Instant::now() < deadline, "no resync");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    interest.settled().await;
    assert_eq!(
        bus.subscribes.load(Ordering::SeqCst),
        5,
        "only the two held subjects"
    );
    let _ = stop.send(true);
}

/// The sweep of the interest-scoped cache relies on this count to see that
/// a subject came to be held while it was deciding what to drop.
#[cfg(feature = "nats")]
#[tokio::test]
async fn subjects_taken_counts_only_newly_held_subjects() {
    let interest = BusInterest::new(Arc::new(RecordingBus::default()));
    let (_, before) = interest.held_subjects();
    interest.add(&sid("a"), 1, "/room/**").await;
    let (held, taken) = interest.held_subjects();
    assert_eq!(taken, before + 1);
    assert!(held.covers("clasp.room.x"));
    assert_eq!(interest.subjects_taken(), taken);

    interest.add(&sid("b"), 1, "/room/**").await;
    interest.remove(&sid("a"), 1).await;
    assert_eq!(interest.subjects_taken(), taken, "already held");

    interest.remove(&sid("b"), 1).await;
    interest.add(&sid("c"), 1, "/room/**").await;
    assert_eq!(interest.subjects_taken(), taken + 1, "held again");
}

#[cfg(feature = "nats")]
#[tokio::test]
async fn holds_answers_for_one_address() {
    let interest = BusInterest::new(Arc::new(RecordingBus::default()));
    interest.add(&sid("a"), 1, "/room/*/level").await;
    assert!(interest.holds("/room/1/level"));
    assert!(!interest.holds("/room/1/mute"));
    assert!(!interest.holds("/hall/1/level"));
}
