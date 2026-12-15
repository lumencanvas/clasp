use super::*;

fn sub(id: u32, pattern: &str, max_rate: Option<u32>, epsilon: Option<f64>) -> Subscription {
    Subscription::new(
        id,
        "s".to_string(),
        pattern,
        Vec::new(),
        SubscribeOptions {
            max_rate,
            epsilon,
            ..Default::default()
        },
    )
    .unwrap()
}

fn throttle(subs: &[Subscription]) -> SessionThrottle {
    let throttle = SessionThrottle::default();
    throttle.sync(subs);
    throttle
}

fn frame(n: u8) -> Bytes {
    Bytes::from(vec![n])
}

#[test]
fn options_without_a_usable_limit_ask_for_nothing() {
    let none = |max_rate, epsilon| {
        Limit::of(&SubscribeOptions {
            max_rate,
            epsilon,
            ..Default::default()
        })
    };
    assert_eq!(none(None, None), None);
    assert_eq!(none(Some(0), None), None);
    assert_eq!(none(None, Some(0.0)), None);
    assert_eq!(none(None, Some(-1.0)), None);
    assert_eq!(none(None, Some(f64::NAN)), None);
    let limit = none(Some(10), None).unwrap();
    assert_eq!(limit.interval, Some(Duration::from_millis(100)));
}

#[test]
fn epsilon_skips_small_changes_of_a_param() {
    let t = throttle(&[sub(1, "/a/**", None, Some(0.5))]);
    let now = Instant::now();
    let admit = |v: f64| t.admit("/a/x", SignalType::Param, Some(v), &frame(0), now);
    assert_eq!(admit(1.0), Verdict::Send, "the first value is always sent");
    assert_eq!(admit(1.2), Verdict::Skip);
    assert_eq!(
        admit(1.4),
        Verdict::Skip,
        "measured from the last value sent"
    );
    assert_eq!(admit(1.6), Verdict::Send);
    assert_eq!(admit(1.2), Verdict::Skip, "1.2 is within 0.5 of 1.6");
    assert_eq!(admit(1.0), Verdict::Send);
    // A value that is not a number is always sent.
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(0), now),
        Verdict::Send
    );
}

#[test]
fn max_rate_holds_the_latest_update_until_the_interval_ends() {
    let t = throttle(&[sub(1, "/a/**", Some(10), None)]);
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(1), at(0)),
        Verdict::Send
    );
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(2), at(10)),
        Verdict::Hold(Some(at(100))),
        "too soon: held, and the caller sets a timer"
    );
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(3), at(20)),
        Verdict::Hold(None),
        "a timer is set already"
    );
    assert_eq!(t.due("/a/x", at(100)), Some(frame(3)), "the latest one");
    assert_eq!(t.due("/a/x", at(100)), None);
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(4), at(150)),
        Verdict::Hold(Some(at(200))),
        "the held update counts as sent at 100"
    );
    // Another address has its own interval.
    assert_eq!(
        t.admit("/a/y", SignalType::Param, None, &frame(5), at(150)),
        Verdict::Send
    );
}

#[test]
fn a_value_within_epsilon_drops_the_held_update() {
    let t = throttle(&[sub(1, "/a/**", Some(10), Some(1.0))]);
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let admit =
        |v: f64, ms: u64| t.admit("/a/x", SignalType::Param, Some(v), &frame(v as u8), at(ms));
    assert_eq!(admit(0.0, 0), Verdict::Send);
    assert_eq!(admit(5.0, 10), Verdict::Hold(Some(at(100))));
    // Back near the value the subscriber has: 5.0 is no longer current.
    assert_eq!(admit(0.5, 20), Verdict::Skip);
    assert_eq!(t.due("/a/x", at(100)), None);
}

#[test]
fn a_subscription_without_limits_lifts_them_where_it_matches() {
    let t = throttle(&[
        sub(1, "/a/**", Some(1), None),
        sub(2, "/a/open/**", None, None),
    ]);
    let now = Instant::now();
    for _ in 0..3 {
        assert_eq!(
            t.admit("/a/open/x", SignalType::Param, None, &frame(0), now),
            Verdict::Send
        );
    }
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(0), now),
        Verdict::Send
    );
    assert!(matches!(
        t.admit("/a/x", SignalType::Param, None, &frame(0), now),
        Verdict::Hold(_)
    ));
}

#[test]
fn of_two_limits_the_looser_one_applies() {
    let t = throttle(&[
        sub(1, "/a/**", Some(1), Some(5.0)),
        sub(2, "/a/**", Some(10), Some(1.0)),
    ]);
    let start = Instant::now();
    let admit = |v: f64, ms: u64| {
        t.admit(
            "/a/x",
            SignalType::Param,
            Some(v),
            &frame(0),
            start + Duration::from_millis(ms),
        )
    };
    assert_eq!(admit(0.0, 0), Verdict::Send);
    assert_eq!(admit(2.0, 150), Verdict::Send, "10 per second, epsilon 1");
}

#[test]
fn events_and_other_types_are_never_thinned() {
    let t = throttle(&[sub(1, "/a/**", Some(1), Some(100.0))]);
    let now = Instant::now();
    for signal in [SignalType::Event, SignalType::Gesture, SignalType::Timeline] {
        for _ in 0..3 {
            assert_eq!(
                t.admit("/a/x", signal, Some(1.0), &frame(0), now),
                Verdict::Send
            );
        }
    }
}

#[test]
fn a_stream_is_rate_limited() {
    let t = throttle(&[sub(1, "/a/**", Some(1), None)]);
    let now = Instant::now();
    assert_eq!(
        t.admit("/a/s", SignalType::Stream, None, &frame(0), now),
        Verdict::Send
    );
    assert!(matches!(
        t.admit("/a/s", SignalType::Stream, None, &frame(0), now),
        Verdict::Hold(_)
    ));
}

#[test]
fn without_a_limited_subscription_the_throttle_is_off() {
    let t = throttle(&[sub(1, "/a/**", None, None)]);
    assert!(!t.is_active());
    let t = throttle(&[sub(1, "/a/**", Some(1), None), sub(2, "/b/**", None, None)]);
    assert!(t.is_active());
    t.untrack(1);
    assert!(!t.is_active());
    let now = Instant::now();
    for _ in 0..3 {
        assert_eq!(
            t.admit("/a/x", SignalType::Param, None, &frame(0), now),
            Verdict::Send
        );
    }
}

#[test]
fn idle_addresses_are_forgotten_past_the_cap() {
    let t = throttle(&[sub(1, "/a/**", Some(1000), None)]);
    let start = Instant::now();
    for i in 0..MAX_SLOTS {
        t.admit(
            &format!("/a/{i}"),
            SignalType::Param,
            None,
            &frame(0),
            start,
        );
    }
    let later = start + Duration::from_secs(5);
    t.admit("/a/new", SignalType::Param, None, &frame(0), later);
    assert_eq!(t.inner.lock().slots.len(), 1);
}

#[test]
fn a_lifted_limit_drops_the_held_update() {
    let limited = sub(1, "/a/**", Some(1), None);
    let t = throttle(std::slice::from_ref(&limited));
    let now = Instant::now();
    let admit = |n: u8| t.admit("/a/x", SignalType::Param, None, &frame(n), now);
    assert_eq!(admit(1), Verdict::Send);
    let Verdict::Hold(Some(at)) = admit(2) else {
        panic!("not held")
    };
    // A subscription without limits lifts them: 3 goes out at once, and
    // the held 2 must not follow it.
    t.sync(&[limited.clone(), sub(2, "/a/**", None, None)]);
    assert_eq!(admit(3), Verdict::Send);
    // Even with the limit back before the timer fires.
    t.sync(&[limited]);
    assert_eq!(t.due("/a/x", at), None);
}

#[test]
fn an_unsubscribed_address_gets_nothing_held() {
    let t = throttle(&[
        sub(1, "/a/**", Some(1), None),
        sub(2, "/b/**", Some(1), None),
    ]);
    let now = Instant::now();
    assert_eq!(
        t.admit("/a/x", SignalType::Param, None, &frame(1), now),
        Verdict::Send
    );
    let Verdict::Hold(Some(at)) = t.admit("/a/x", SignalType::Param, None, &frame(2), now) else {
        panic!("not held")
    };
    t.untrack(1);
    assert_eq!(t.due("/a/x", at), None);
}

#[test]
fn a_value_that_is_not_a_number_resets_epsilon() {
    let t = throttle(&[sub(1, "/a/**", None, Some(0.5))]);
    let now = Instant::now();
    let admit = |v: Option<f64>| t.admit("/a/x", SignalType::Param, v, &frame(0), now);
    assert_eq!(admit(Some(1.0)), Verdict::Send);
    assert_eq!(admit(None), Verdict::Send, "a string, say");
    // The subscriber holds the string now, not 1.0.
    assert_eq!(admit(Some(1.2)), Verdict::Send);
}

#[test]
fn epsilon_reads_the_value_of_a_stream_sample() {
    use clasp_core::{Message, PublishMessage, Value};
    let sample = |signal, value| {
        Message::Publish(PublishMessage {
            address: "/a/s".to_string(),
            signal: Some(signal),
            value: Some(value),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        })
    };
    assert_eq!(
        numeric(&sample(SignalType::Stream, Value::Float(0.25))),
        Some(0.25)
    );
    assert_eq!(
        numeric(&sample(SignalType::Event, Value::Float(0.25))),
        None
    );
}

#[test]
fn slots_past_the_cap_are_swept_once_per_doubling() {
    let t = throttle(&[sub(1, "/a/**", Some(1000), None)]);
    let now = Instant::now();
    // Every slot is recent, so a sweep frees none; the next one waits until
    // the map has doubled rather than running for every new address.
    for i in 0..MAX_SLOTS + 10 {
        t.admit(&format!("/a/{i}"), SignalType::Param, None, &frame(0), now);
    }
    let inner = t.inner.lock();
    assert_eq!(inner.slots.len(), MAX_SLOTS + 10);
    assert_eq!(inner.sweep_at, 2 * MAX_SLOTS);
}
