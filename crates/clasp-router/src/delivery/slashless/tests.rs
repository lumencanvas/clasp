//! The spelling a client that leaves the `/` off addresses is sent back.

use super::*;
use clasp_core::{
    BundleMessage, ErrorMessage, GetMessage, ParamValue, PublishMessage, QoS, SetMessage,
    SignalType, SnapshotMessage, SubscribeMessage, UnsubscribeMessage, Value,
};

fn subscribe(id: u32, pattern: &str) -> Message {
    Message::Subscribe(SubscribeMessage {
        id,
        pattern: pattern.to_string(),
        types: vec![],
        options: None,
    })
}

fn get(address: &str) -> Message {
    Message::Get(GetMessage {
        address: address.to_string(),
        correlation_id: None,
    })
}

fn set(address: &str) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(1),
        revision: Some(2),
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn publish(address: &str) -> Message {
    Message::Publish(PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: Some(Value::Int(1)),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    })
}

fn param(address: &str) -> ParamValue {
    ParamValue {
        address: address.to_string(),
        value: Value::Int(1),
        revision: 2,
        writer: None,
        timestamp: None,
    }
}

fn snapshot(addresses: &[&str]) -> Message {
    Message::Snapshot(SnapshotMessage {
        params: addresses.iter().map(|a| param(a)).collect(),
        correlation_id: None,
    })
}

fn record(sent: &[Message]) -> Slashless {
    let record = Slashless::begin(vec![]);
    for message in sent {
        record.inbound(message);
    }
    record
}

fn frame(message: &Message) -> Bytes {
    codec::encode(message).unwrap()
}

/// The addresses of the frames the session is sent for `message`.
fn sent(record: &Slashless, message: &Message) -> Vec<Vec<String>> {
    let frames = match record.outbound(frame(message)) {
        Spelled::AsIs(data) => {
            assert_eq!(data, frame(message), "an unchanged frame is the same bytes");
            vec![data]
        }
        Spelled::One(data) => vec![data],
        Spelled::Both { bare, slashed } => vec![bare, slashed],
    };
    frames
        .iter()
        .map(|data| addresses(&codec::decode_without_limits(data).unwrap().0))
        .collect()
}

fn addresses(message: &Message) -> Vec<String> {
    match message {
        Message::Set(m) => vec![m.address.clone()],
        Message::Publish(m) => vec![m.address.clone()],
        Message::Snapshot(m) => m.params.iter().map(|p| p.address.clone()).collect(),
        Message::Bundle(m) => m.messages.iter().flat_map(addresses).collect(),
        Message::Error(m) => m.address.clone().into_iter().collect(),
        other => panic!("unexpected {other:?}"),
    }
}

fn one(addresses: &[&str]) -> Vec<Vec<String>> {
    vec![addresses.iter().map(|a| a.to_string()).collect()]
}

#[test]
fn a_bare_subscription_is_sent_the_bare_address() {
    let record = record(&[subscribe(1, "room/**")]);
    assert_eq!(sent(&record, &set("/room/a")), one(&["room/a"]));
    assert_eq!(sent(&record, &publish("/room/e")), one(&["room/e"]));
}

#[test]
fn an_address_no_bare_subscription_matches_is_left_as_it_is() {
    let record = record(&[subscribe(1, "room/**"), subscribe(2, "/other/**")]);
    assert_eq!(sent(&record, &set("/other/a")), one(&["/other/a"]));
    assert_eq!(sent(&record, &set("/elsewhere")), one(&["/elsewhere"]));
}

#[test]
fn an_address_both_kinds_match_is_sent_in_both_spellings() {
    let record = record(&[subscribe(1, "room/**"), subscribe(2, "/room/a")]);
    assert_eq!(
        sent(&record, &set("/room/a")),
        vec![vec!["room/a".to_string()], vec!["/room/a".to_string()]]
    );
}

/// The session's subscriptions from before its first bare address count
/// as slashed.
#[test]
fn subscriptions_made_before_the_record_are_slashed() {
    let existing = crate::subscription::Subscription::new(
        7,
        "s".into(),
        "/room/**",
        vec![],
        Default::default(),
    )
    .unwrap();
    let record = Slashless::begin(vec![existing]);
    record.inbound(&subscribe(1, "room/a"));
    assert_eq!(
        sent(&record, &set("/room/a")),
        vec![vec!["room/a".to_string()], vec!["/room/a".to_string()]]
    );
    assert_eq!(sent(&record, &set("/room/b")), one(&["/room/b"]));
}

#[test]
fn an_unsubscribed_bare_subscription_is_forgotten() {
    let record = record(&[
        subscribe(1, "room/**"),
        Message::Unsubscribe(UnsubscribeMessage { id: 1 }),
    ]);
    assert_eq!(sent(&record, &set("/room/a")), one(&["/room/a"]));
}

#[test]
fn a_resubscription_with_the_same_id_replaces_the_spelling() {
    let record = record(&[subscribe(1, "room/**"), subscribe(1, "/room/**")]);
    assert_eq!(sent(&record, &set("/room/a")), one(&["/room/a"]));
}

#[test]
fn a_bare_get_is_answered_once_in_its_spelling() {
    let record = record(&[get("room/a")]);
    assert_eq!(
        sent(&record, &snapshot(&["/room/a", "/room/b"])),
        one(&["room/a", "/room/b"])
    );
    // Answered: the next snapshot that holds it keeps the slash.
    assert_eq!(sent(&record, &snapshot(&["/room/a"])), one(&["/room/a"]));
}

#[test]
fn two_bare_gets_of_one_address_are_answered_twice() {
    let record = record(&[get("room/a"), get("room/a")]);
    assert_eq!(sent(&record, &snapshot(&["/room/a"])), one(&["room/a"]));
    assert_eq!(sent(&record, &snapshot(&["/room/a"])), one(&["room/a"]));
    assert_eq!(sent(&record, &snapshot(&["/room/a"])), one(&["/room/a"]));
}

#[test]
fn a_snapshot_param_both_kinds_match_is_held_twice() {
    let record = record(&[subscribe(1, "room/**"), subscribe(2, "/**")]);
    assert_eq!(
        sent(&record, &snapshot(&["/room/a", "/x"])),
        one(&["room/a", "/room/a", "/x"])
    );
}

#[test]
fn a_refused_bare_get_names_its_address_as_sent() {
    let record = record(&[get("room/a")]);
    let error = Message::Error(ErrorMessage {
        code: 404,
        message: "not found".into(),
        address: Some("/room/a".into()),
        correlation_id: None,
    });
    assert_eq!(sent(&record, &error), one(&["room/a"]));
}

#[test]
fn a_bundle_is_spelled_message_by_message() {
    let record = record(&[subscribe(1, "room/**"), subscribe(2, "/room/b")]);
    let bundle = Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![set("/room/a"), set("/room/b"), set("/x")],
    });
    assert_eq!(
        sent(&record, &bundle),
        one(&["room/a", "room/b", "/room/b", "/x"])
    );
}

#[test]
fn the_frame_keeps_its_qos_and_timestamp() {
    let record = record(&[subscribe(1, "room/**")]);
    let data = codec::encode_with_options(&set("/room/a"), Some(QoS::Commit), Some(123)).unwrap();
    let Spelled::One(rewritten) = record.outbound(data) else {
        panic!("rewritten");
    };
    let (message, frame) = codec::decode_without_limits(&rewritten).unwrap();
    assert_eq!(addresses(&message), vec!["room/a"]);
    assert_eq!(frame.flags.qos, QoS::Commit);
    assert_eq!(frame.timestamp, Some(123));
}

#[test]
fn a_record_without_bare_subscriptions_or_gets_leaves_frames_alone() {
    let record = record(&[subscribe(1, "/room/**"), set("room/a")]);
    assert!(matches!(
        record.outbound(frame(&set("/room/a"))),
        Spelled::AsIs(_)
    ));
}

#[test]
fn the_root_address_keeps_its_slash() {
    let record = record(&[subscribe(1, "**")]);
    assert_eq!(sent(&record, &set("/")), one(&["/"]));
}

#[test]
fn the_bare_copy_has_its_own_coalesce_key() {
    let key = Some(Arc::from("/room/a"));
    assert_eq!(bare_key(&key).as_deref(), Some("room/a"));
    assert_eq!(bare_key(&None), None);
}
