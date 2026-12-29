//! Unit tests of how the client hands messages to its subscriptions.

use super::*;
use clasp_core::{AckMessage, LoggedMessage};
use parking_lot::Mutex;

struct Harness {
    subscriptions: Arc<Subscriptions>,
    params: Arc<DashMap<String, Value>>,
    pending_gets: Arc<PendingGets>,
    signals: Arc<DashMap<String, SignalDefinition>>,
    last_error: Arc<RwLock<Option<ErrorMessage>>>,
    seen: Arc<Mutex<Vec<(u32, String)>>>,
}

impl Harness {
    fn new() -> Self {
        Self {
            subscriptions: Arc::new(Subscriptions::default()),
            params: Arc::new(DashMap::new()),
            pending_gets: Arc::new(PendingGets::default()),
            signals: Arc::new(DashMap::new()),
            last_error: Arc::new(RwLock::new(None)),
            seen: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Register subscription `id`; `cursor` makes it resumable.
    fn subscribe(&self, id: u32, pattern: &str, cursor: Option<u64>) {
        let seen = Arc::clone(&self.seen);
        self.subscriptions.insert(
            id,
            ClientSubscription {
                pattern: pattern.to_string(),
                callback: Box::new(move |_, address| seen.lock().push((id, address.to_string()))),
                held: None,
                cursor: cursor.map(AtomicU64::new),
                since: AtomicU64::new(u64::MAX),
                limits: SubscribeLimits::NONE,
            },
        );
    }

    /// Register subscription `id` whose held values are noted apart, with
    /// the id plus 1000.
    fn subscribe_changes(&self, id: u32, pattern: &str) {
        let seen = Arc::clone(&self.seen);
        let held = Arc::clone(&self.seen);
        self.subscriptions.insert(
            id,
            ClientSubscription {
                pattern: pattern.to_string(),
                callback: Box::new(move |_, address| seen.lock().push((id, address.to_string()))),
                held: Some(Box::new(move |_, address| {
                    held.lock().push((id + 1000, address.to_string()))
                })),
                cursor: None,
                since: AtomicU64::new(u64::MAX),
                limits: SubscribeLimits::NONE,
            },
        );
    }

    fn receive(&self, msg: Message) {
        handle_message(
            &msg,
            &self.params,
            &self.subscriptions,
            &self.pending_gets,
            &self.signals,
            &self.last_error,
        );
    }

    fn logged(&self, seq: u64, address: &str) {
        self.receive(Message::Logged(LoggedMessage {
            seq,
            publish: PublishMessage {
                address: address.to_string(),
                signal: Some(SignalType::Event),
                value: None,
                payload: Some(Value::Int(seq as i64)),
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            },
        }));
    }

    fn ack(&self, id: u32, address: &str, position: u64) {
        self.receive(Message::Ack(AckMessage {
            address: Some(address.to_string()),
            revision: Some(position),
            locked: None,
            holder: None,
            correlation_id: Some(id),
        }));
    }

    fn cursor(&self, id: u32) -> Option<u64> {
        self.subscriptions.map.get(&id).unwrap().resume_option()
    }

    fn snapshot(&self, params: &[(&str, Value, u64)]) {
        self.receive(Message::Snapshot(clasp_core::SnapshotMessage {
            params: params
                .iter()
                .map(|(address, value, revision)| clasp_core::ParamValue {
                    address: address.to_string(),
                    value: value.clone(),
                    revision: *revision,
                    writer: None,
                    timestamp: None,
                })
                .collect(),
            correlation_id: None,
        }));
    }

    fn set(&self, address: &str, value: Value, revision: u64) {
        self.receive(Message::Set(SetMessage {
            address: address.to_string(),
            value,
            revision: Some(revision),
            lock: false,
            unlock: false,
            ttl: None,
        }));
    }

    fn take(&self) -> Vec<(u32, String)> {
        std::mem::take(&mut *self.seen.lock())
    }
}

fn at(id: u32, address: &str) -> (u32, String) {
    (id, address.to_string())
}

/// The snapshot after WELCOME and the one a SUBSCRIBE gets can both hold
/// a value; a subscription made before either is given it once.
#[test]
fn a_subscription_made_before_the_connect_snapshot_gets_each_value_once() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    assert_eq!(h.take(), vec![at(1, "/a/x")]);
}

#[test]
fn a_new_subscription_gets_values_an_older_one_already_had() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.set("/a/x", Value::Int(1), 3);
    h.subscribe(2, "/a/x", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    assert_eq!(h.take(), vec![at(1, "/a/x"), at(2, "/a/x")]);
}

/// A value repeated for one new subscription is not repeated to it again
/// when the next new subscription's snapshot holds it too.
#[test]
fn a_repeated_value_reaches_each_new_subscription_once() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.subscribe(2, "/a/x", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.subscribe(3, "/a/*", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    assert_eq!(h.take(), vec![at(1, "/a/x"), at(2, "/a/x"), at(3, "/a/x")]);
}

/// Each WELCOME, a reconnect's included, makes held values new again: the
/// first snapshot after it gives them to every subscription once more.
#[test]
fn held_values_repeat_once_after_the_welcome_of_a_reconnect() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.subscribe(2, "/a/x", None);
    h.subscriptions.forget_arrivals();
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    // The subscriptions are called in no set order.
    let mut seen = h.take();
    seen.sort();
    assert_eq!(seen, vec![at(1, "/a/x"), at(2, "/a/x")]);
    h.subscriptions.forget_arrivals();
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    let mut seen = h.take();
    seen.sort();
    assert_eq!(seen, vec![at(1, "/a/x"), at(2, "/a/x")]);
}

#[test]
fn a_new_revision_goes_to_every_subscription() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.snapshot(&[("/a/x", Value::Int(2), 4)]);
    // The same value written again, perhaps while the client was away.
    h.snapshot(&[("/a/x", Value::Int(2), 5)]);
    assert_eq!(h.take().len(), 3);
}

/// A router that restarted counts revisions from the start again.
#[test]
fn a_different_value_at_the_same_revision_goes_to_every_subscription() {
    let h = Harness::new();
    h.subscribe(1, "/a/**", None);
    h.snapshot(&[("/a/x", Value::Int(1), 1)]);
    h.snapshot(&[("/a/x", Value::Float(1.0), 1)]);
    h.snapshot(&[("/a/x", Value::Int(5), 1)]);
    assert_eq!(h.take().len(), 3);
    assert_eq!(*h.params.get("/a/x").unwrap(), Value::Int(5));
}

/// A subscription added while values arrive is never left without one:
/// until its start is recorded, nothing is skipped for it.
#[test]
fn a_subscription_not_yet_dated_skips_nothing() {
    let h = Harness::new();
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    h.subscribe(1, "/a/**", None);
    h.subscriptions
        .map
        .get(&1)
        .unwrap()
        .since
        .store(u64::MAX, Ordering::SeqCst);
    h.snapshot(&[("/a/x", Value::Int(1), 3)]);
    assert_eq!(h.take(), vec![at(1, "/a/x")]);
}

#[test]
fn a_resumable_subscription_drops_events_at_or_below_its_cursor() {
    let h = Harness::new();
    h.subscribe(1, "/chat/**", Some(5));
    h.logged(5, "/chat/a");
    h.logged(6, "/chat/b");
    h.logged(6, "/chat/b");
    h.logged(4, "/chat/c");
    h.logged(7, "/lights/1");
    assert_eq!(h.take(), vec![(1, "/chat/b".to_string())]);
    assert_eq!(h.cursor(1), Some(6), "an unmatched address leaves it");
}

#[test]
fn a_cursor_starting_from_the_present_takes_the_first_sequence() {
    let h = Harness::new();
    h.subscribe(1, "/chat/**", Some(CURSOR_UNKNOWN));
    h.logged(40, "/chat/a");
    h.logged(41, "/chat/b");
    assert_eq!(h.take().len(), 2);
    assert_eq!(h.cursor(1), Some(41));
}

#[test]
fn the_catch_up_ack_moves_the_cursor_forward_only() {
    let h = Harness::new();
    h.subscribe(1, "/chat/**", Some(CURSOR_UNKNOWN));
    h.ack(1, "/chat/**", 30);
    assert_eq!(h.cursor(1), Some(30), "a position with nothing sent");
    h.ack(1, "/chat/**", 20);
    assert_eq!(h.cursor(1), Some(30));
    h.logged(30, "/chat/a");
    assert!(h.take().is_empty(), "the position covers seq 30");
    h.logged(31, "/chat/a");
    assert_eq!(h.take().len(), 1);
}

#[test]
fn an_ack_for_another_subscription_or_pattern_is_ignored() {
    let h = Harness::new();
    h.subscribe(1, "/chat/**", Some(10));
    h.subscribe(2, "/other/**", None);
    h.ack(1, "/lights/**", 50);
    h.ack(2, "/other/**", 50);
    h.ack(3, "/chat/**", 50);
    assert_eq!(h.cursor(1), Some(10));
    assert_eq!(h.cursor(2), None, "a plain subscription has no cursor");
}

#[test]
fn a_plain_subscription_gets_each_logged_event_once() {
    let h = Harness::new();
    h.subscribe(1, "/**", None);
    h.subscribe(2, "/chat/**", Some(CURSOR_UNKNOWN));
    h.logged(10, "/chat/a");
    h.logged(11, "/chat/b");
    // A second resumable subscription replays from the start; the
    // plain one has already had these.
    h.subscribe(3, "/chat/**", Some(0));
    h.logged(10, "/chat/a");
    h.logged(11, "/chat/b");
    h.logged(12, "/chat/c");
    let seen = h.take();
    let for_sub = |id| {
        seen.iter()
            .filter(|(s, _)| *s == id)
            .map(|(_, a)| a.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(for_sub(1), vec!["/chat/a", "/chat/b", "/chat/c"]);
    assert_eq!(for_sub(2), vec!["/chat/a", "/chat/b", "/chat/c"]);
    assert_eq!(for_sub(3), vec!["/chat/a", "/chat/b", "/chat/c"]);
}

#[test]
fn a_plain_publish_reaches_resumable_subscriptions_unchanged() {
    let h = Harness::new();
    h.subscribe(1, "/chat/**", Some(10));
    h.receive(Message::Publish(PublishMessage {
        address: "/chat/a".to_string(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(Value::Null),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }));
    assert_eq!(h.take(), vec![(1, "/chat/a".to_string())]);
    assert_eq!(h.cursor(1), Some(10));
}

/// A bridge to equipment keeps values the router held apart from new ones:
/// the snapshot goes to the held callback, a later SET to the other.
#[test]
fn held_values_go_apart_from_changes() {
    let h = Harness::new();
    h.subscribe_changes(1, "/plc/**");
    h.snapshot(&[("/plc/setpoint", Value::Int(40), 3)]);
    h.set("/plc/setpoint", Value::Int(50), 4);
    // After a reconnect the snapshot comes again, and is held again.
    h.snapshot(&[("/plc/setpoint", Value::Int(50), 4)]);
    assert_eq!(
        h.take(),
        vec![at(1001, "/plc/setpoint"), at(1, "/plc/setpoint")]
    );
    h.snapshot(&[("/plc/setpoint", Value::Int(60), 5)]);
    assert_eq!(h.take(), vec![at(1001, "/plc/setpoint")]);
}
