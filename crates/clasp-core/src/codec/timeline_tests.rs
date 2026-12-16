//! A timeline crosses the wire as the PUBLISH value (see
//! `types/timeline_value.rs`).

use super::*;

fn timeline() -> TimelineData {
    TimelineData::new(vec![
        TimelineKeyframe {
            time: 0,
            value: Value::Float(0.0),
            easing: EasingType::Linear,
            bezier: None,
        },
        TimelineKeyframe {
            time: 1_000_000,
            value: Value::Float(1.0),
            easing: EasingType::EaseOut,
            bezier: None,
        },
    ])
    .with_loop(true)
}

fn publish(value: Option<Value>, timeline: Option<TimelineData>) -> Message {
    Message::Publish(PublishMessage {
        address: "/show/fade".into(),
        signal: Some(SignalType::Timeline),
        value,
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: Some(42),
        timeline,
    })
}

fn decoded(message: &Message) -> PublishMessage {
    match decode(&encode(message).unwrap()).unwrap().0 {
        Message::Publish(p) => p,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_timeline_crosses_the_wire() {
    let got = decoded(&publish(None, Some(timeline())));
    assert_eq!(got.timeline, Some(timeline()));
    // Code that reads the value, as client callbacks do, gets the map.
    assert_eq!(got.value, Some(timeline().to_value()));
    // Encoded again it is the same timeline.
    assert_eq!(decoded(&Message::Publish(got)).timeline, Some(timeline()));
}

#[test]
fn a_timeline_sent_as_a_map_is_read_as_one() {
    let got = decoded(&publish(Some(timeline().to_value()), None));
    assert_eq!(got.timeline, Some(timeline()));
}

#[test]
fn only_a_timeline_signal_is_read_as_a_timeline() {
    let Message::Publish(mut event) = publish(Some(timeline().to_value()), None) else {
        unreachable!()
    };
    event.signal = Some(SignalType::Event);
    let got = decoded(&Message::Publish(event));
    assert_eq!(got.timeline, None);
    assert_eq!(got.value, Some(timeline().to_value()));
}

#[test]
fn a_value_that_is_not_a_timeline_is_left_as_it_is() {
    let got = decoded(&publish(Some(Value::Float(0.5)), None));
    assert_eq!(got.timeline, None);
    assert_eq!(got.value, Some(Value::Float(0.5)));
}

/// The bytes the JavaScript codec writes for a Timeline PUBLISH to
/// /show/fade (bindings/js/packages/clasp-core/tests/timeline.test.ts).
/// It sends every number as a float.
const JS_FADE_PUBLISH: &str = "2080000a2f73686f772f66616465010b000200096b65796672616d65730a00020b0003000474696d65070000000000000000000576616c75650700000000000000000006656173696e670800066c696e6561720b0003000474696d6507412e848000000000000576616c7565073ff00000000000000006656173696e67080008656173652d6f757400046c6f6f700101";

#[test]
fn a_timeline_from_the_javascript_codec_is_read() {
    let bytes: Vec<u8> = (0..JS_FADE_PUBLISH.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&JS_FADE_PUBLISH[i..i + 2], 16).unwrap())
        .collect();
    let Message::Publish(publish) = decode_message(&bytes).unwrap() else {
        panic!("not a PUBLISH");
    };
    assert_eq!(publish.address, "/show/fade");
    assert_eq!(publish.signal, Some(SignalType::Timeline));
    let mut expected = timeline();
    expected.keyframes[0].value = Value::Float(0.0);
    expected.keyframes[1].value = Value::Float(1.0);
    assert_eq!(publish.timeline, Some(expected));
}
