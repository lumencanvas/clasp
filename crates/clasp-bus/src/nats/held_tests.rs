use super::*;
use clasp_core::{codec, GesturePhase, Message, PublishMessage, SetMessage, SignalType, Value};

fn set(address: &str, v: i64) -> Bytes {
    codec::encode(&Message::Set(SetMessage {
        address: address.into(),
        value: Value::Int(v),
        revision: Some(v as u64),
        lock: false,
        unlock: false,
        ttl: None,
    }))
    .unwrap()
}

fn publish(signal: SignalType, phase: Option<GesturePhase>) -> Bytes {
    codec::encode(&Message::Publish(PublishMessage {
        address: "/a/e".into(),
        signal: Some(signal),
        value: Some(Value::Int(1)),
        payload: None,
        samples: None,
        rate: None,
        id: Some(1),
        phase,
        timestamp: None,
        timeline: None,
    }))
    .unwrap()
}

fn item(subject: &str, payload: Bytes, at: Instant) -> Item {
    Item {
        subject: async_nats::Subject::from(subject),
        kind: Kind::of(&payload),
        payload,
        at,
    }
}

fn drain(held: &mut Held) -> Vec<(String, Bytes)> {
    std::iter::from_fn(|| held.next())
        .map(|i| (i.subject.to_string(), i.payload))
        .collect()
}

#[test]
fn kinds_follow_the_signal() {
    use GesturePhase::*;
    assert_eq!(Kind::of(&set("/a/x", 1)), Kind::Param);
    assert_eq!(Kind::of(&publish(SignalType::Event, None)), Kind::Ordered);
    assert_eq!(
        Kind::of(&publish(SignalType::Timeline, None)),
        Kind::Ordered
    );
    assert_eq!(Kind::of(&publish(SignalType::Stream, None)), Kind::Sample);
    assert_eq!(
        Kind::of(&publish(SignalType::Gesture, Some(Start))),
        Kind::Sample
    );
    assert_eq!(
        Kind::of(&publish(SignalType::Gesture, Some(Move))),
        Kind::Sample
    );
    assert_eq!(
        Kind::of(&publish(SignalType::Gesture, Some(End))),
        Kind::Ordered
    );
    assert_eq!(
        Kind::of(&publish(SignalType::Gesture, Some(Cancel))),
        Kind::Ordered
    );
    assert_eq!(Kind::of(b"state sync request"), Kind::Ordered);
}

#[test]
fn only_the_latest_set_per_subject_is_kept_in_first_held_order() {
    let now = Instant::now();
    let mut held = Held::default();
    let first_x = item("clasp.a.x", set("/a/x", 1), now);
    let freed_by_first = first_x.size();
    assert_eq!(held.hold(first_x), 0);
    assert_eq!(held.hold(item("clasp.a.y", set("/a/y", 1), now)), 0);
    assert_eq!(
        held.hold(item("clasp.a.x", set("/a/x", 2), now)),
        freed_by_first
    );
    held.hold(item("clasp.a.x", set("/a/x", 3), now));
    assert_eq!(held.dropped(), 2);
    assert_eq!(
        drain(&mut held),
        vec![
            ("clasp.a.x".to_string(), set("/a/x", 3)),
            ("clasp.a.y".to_string(), set("/a/y", 1)),
        ]
    );
    assert!(held.is_empty());
}

#[test]
fn samples_are_not_held_and_events_wait_in_order_until_too_old() {
    let t0 = Instant::now();
    let mut held = Held::default();
    let sample = item("clasp.a.s", publish(SignalType::Stream, None), t0);
    let size = sample.size();
    assert_eq!(held.hold(sample), size, "a sample is let go at once");
    assert!(held.is_empty());

    let old = publish(SignalType::Event, None);
    let new = publish(SignalType::Gesture, Some(GesturePhase::End));
    held.hold(item("clasp.a.e", old.clone(), t0));
    held.hold(item("clasp.a.g", new.clone(), t0 + Duration::from_secs(3)));
    let max = Duration::from_secs(5);
    assert_eq!(
        held.prune(t0 + Duration::from_secs(5), max),
        0,
        "at the age"
    );
    let freed = held.prune(t0 + Duration::from_secs(6), max);
    assert_eq!(freed, "clasp.a.e".len() + old.len());
    assert_eq!(drain(&mut held), vec![("clasp.a.g".to_string(), new)]);
    assert_eq!(held.dropped(), 2);
}

#[test]
fn sets_go_before_events_and_an_item_put_back_keeps_its_place() {
    let now = Instant::now();
    let mut held = Held::default();
    let event = publish(SignalType::Event, None);
    held.hold(item("clasp.a.e", event.clone(), now));
    held.hold(item("clasp.a.x", set("/a/x", 1), now));
    held.hold(item("clasp.a.y", set("/a/y", 1), now));

    let x = held.next().unwrap();
    assert_eq!(&*x.subject, "clasp.a.x");
    assert_eq!(held.put_back(x), 0);
    let x = held.next().unwrap();
    assert_eq!(&*x.subject, "clasp.a.x", "put back at the front");

    // A newer SET to the subject arrived while it was out: the old one goes.
    held.hold(item("clasp.a.x", set("/a/x", 2), now));
    let size = x.size();
    assert_eq!(held.put_back(x), size);
    let e = held.next().unwrap();
    assert_eq!(&*e.subject, "clasp.a.y");
    held.put_back(e);
    assert_eq!(
        drain(&mut held),
        vec![
            ("clasp.a.y".to_string(), set("/a/y", 1)),
            ("clasp.a.x".to_string(), set("/a/x", 2)),
            ("clasp.a.e".to_string(), event),
        ]
    );
}
