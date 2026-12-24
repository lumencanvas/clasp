use super::*;
use clasp_core::{PublishMessage, SetMessage, SignalType, Value};
use mqttbytes::v4::{read, Packet};

fn frame(message: &Message) -> Bytes {
    codec::encode(message).unwrap()
}

fn set(address: &str, value: f64) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value: Value::Float(value),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn event(address: &str, payload: Value) -> Message {
    Message::Publish(PublishMessage {
        address: address.into(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(payload),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    })
}

fn topic_and_payload(packet: &Bytes) -> (String, Vec<u8>) {
    let mut buf = BytesMut::from(&packet[..]);
    match read(&mut buf, 1 << 20).unwrap() {
        Packet::Publish(p) => (p.topic, p.payload.to_vec()),
        other => panic!("not a PUBLISH: {other:?}"),
    }
}

#[test]
fn a_set_and_an_event_become_publishes_under_the_default_namespace() {
    let ns: Arc<str> = Arc::from("/mqtt");
    let (topic, payload) =
        topic_and_payload(&packet_for(&frame(&set("/mqtt/a/b", 1.5)), &ns).unwrap());
    assert_eq!(topic, "a/b");
    assert_eq!(payload, b"1.5");

    let (topic, _) =
        topic_and_payload(&packet_for(&frame(&event("/mqtt/cue", Value::Int(3))), &ns).unwrap());
    assert_eq!(topic, "cue");
}

#[test]
fn a_configured_namespace_is_stripped_from_the_topic() {
    let ns: Arc<str> = Arc::from("/devices");
    let (topic, _) =
        topic_and_payload(&packet_for(&frame(&set("/devices/t/1", 2.0)), &ns).unwrap());
    assert_eq!(topic, "t/1");
}

#[test]
fn the_same_frame_is_encoded_once_and_shared() {
    let ns: Arc<str> = Arc::from("/mqtt");
    let shared = frame(&set("/mqtt/fan/out", 7.0));
    let first = packet_for(&shared, &ns).unwrap();
    let second = packet_for(&shared.clone(), &ns).unwrap();
    assert_eq!(
        first.as_ptr(),
        second.as_ptr(),
        "second delivery reuses the packet"
    );

    // Another namespace (another adapter) does not get the cached packet.
    let other: Arc<str> = Arc::from("/other");
    let third = packet_for(&shared, &other).unwrap();
    assert_ne!(first.as_ptr(), third.as_ptr());
}

#[test]
fn clients_with_their_own_namespace_arc_share_the_packet() {
    // The adapter makes one Arc per connection, so equal names must match.
    let a: Arc<str> = Arc::from("/mqtt");
    let b: Arc<str> = Arc::from("/mqtt");
    let shared = frame(&set("/mqtt/two/clients", 3.0));
    let first = packet_for(&shared, &a).unwrap();
    let second = packet_for(&shared, &b).unwrap();
    assert_eq!(first.as_ptr(), second.as_ptr());
}

#[test]
fn a_new_frame_of_the_same_length_is_not_confused_with_the_last() {
    let ns: Arc<str> = Arc::from("/mqtt");
    let a = frame(&set("/mqtt/x/a", 1.0));
    let b = frame(&set("/mqtt/x/b", 1.0));
    assert_eq!(a.len(), b.len());
    let (ta, _) = topic_and_payload(&packet_for(&a, &ns).unwrap());
    let (tb, _) = topic_and_payload(&packet_for(&b, &ns).unwrap());
    assert_eq!((ta.as_str(), tb.as_str()), ("x/a", "x/b"));
}

#[test]
fn messages_without_an_mqtt_form_give_nothing() {
    let ns: Arc<str> = Arc::from("/mqtt");
    let ping = frame(&Message::Ping);
    assert!(packet_for(&ping, &ns).is_none());
    assert!(
        packet_for(&ping, &ns).is_none(),
        "and the cached miss stays a miss"
    );
}
