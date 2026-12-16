//! Address and pattern limits, checked when a message bound for a router
//! is decoded: length, segment count and `**` count.

use clasp_core::codec::{decode, decode_message, encode};
use clasp_core::limits::{MAX_ADDRESS_BYTES, MAX_DOUBLE_WILDCARDS, MAX_SEGMENTS};
use clasp_core::{
    BundleMessage, Error, GetMessage, Message, ParamValue, SetMessage, SnapshotMessage,
    SubscribeMessage, Value,
};

fn set(address: &str) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(1),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn subscribe(pattern: &str) -> Message {
    Message::Subscribe(SubscribeMessage {
        id: 1,
        pattern: pattern.to_string(),
        types: vec![],
        options: None,
    })
}

fn round_trip(msg: &Message) -> clasp_core::Result<Message> {
    let frame = encode(msg).expect("encodes");
    decode(&frame).map(|(m, _)| m)
}

fn refused(msg: &Message) -> bool {
    matches!(round_trip(msg), Err(Error::InvalidAddress(_)))
}

/// An address of exactly `len` bytes.
fn address_of_len(len: usize) -> String {
    let mut a = String::from("/");
    a.push_str(&"x".repeat(len - 1));
    a
}

fn address_with_segments(n: usize) -> String {
    (0..n).map(|i| format!("/s{i}")).collect()
}

#[test]
fn an_address_at_the_length_limit_decodes_and_one_byte_more_is_refused() {
    assert!(round_trip(&set(&address_of_len(MAX_ADDRESS_BYTES))).is_ok());
    assert!(refused(&set(&address_of_len(MAX_ADDRESS_BYTES + 1))));
}

#[test]
fn segments_beyond_the_limit_are_refused() {
    assert!(round_trip(&set(&address_with_segments(MAX_SEGMENTS))).is_ok());
    assert!(refused(&set(&address_with_segments(MAX_SEGMENTS + 1))));
}

#[test]
fn patterns_with_too_many_double_wildcards_are_refused() {
    let pattern = |n: usize| "/a/**".repeat(n);
    assert!(round_trip(&subscribe(&pattern(MAX_DOUBLE_WILDCARDS))).is_ok());
    assert!(refused(&subscribe(&pattern(MAX_DOUBLE_WILDCARDS + 1))));
    // `**` inside a segment counts too.
    let partial = "/a**".repeat(MAX_DOUBLE_WILDCARDS + 1);
    assert!(refused(&subscribe(&partial)));
}

#[test]
fn every_router_bound_address_field_is_checked() {
    let long = address_of_len(MAX_ADDRESS_BYTES + 1);
    assert!(refused(&Message::Get(GetMessage {
        address: long.clone(),
        correlation_id: None,
    })));
    assert!(refused(&subscribe(&long)));
    assert!(refused(&Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![set("/ok"), set(&long)],
    })));
}

#[test]
fn client_bound_snapshots_are_not_checked() {
    // A relay may hold values written before the limits existed; a client
    // must not drop a whole snapshot because of one of them.
    let snapshot = Message::Snapshot(SnapshotMessage {
        params: vec![ParamValue {
            address: address_of_len(MAX_ADDRESS_BYTES * 2),
            value: Value::Int(1),
            revision: 1,
            writer: None,
            timestamp: None,
        }],
        correlation_id: None,
    });
    assert!(round_trip(&snapshot).is_ok());
}

#[test]
fn legacy_messagepack_is_checked_too() {
    let msg = set(&address_of_len(MAX_ADDRESS_BYTES + 1));
    let bytes = rmp_serde::to_vec_named(&msg).expect("msgpack");
    assert!(matches!(
        decode_message(&bytes),
        Err(Error::InvalidAddress(_))
    ));
}

#[test]
fn an_address_without_a_leading_slash_is_refused() {
    // The trie looks up "a/b" as "/a/b" while the state store keeps them
    // apart, so a value written to one was delivered under the other.
    assert!(refused(&set("a/b")));
    assert!(refused(&subscribe("a/**")));
    assert!(refused(&set("")));
    assert!(round_trip(&set("/a/b")).is_ok());
    assert!(round_trip(&subscribe("/**")).is_ok());
    assert!(round_trip(&subscribe("/")).is_ok());
}

/// An empty segment in the middle is refused, as `Address::parse` and the
/// spec refuse it. The decoder let `/a//b` through; the router stored it,
/// but the cluster bus could not carry it, so it stayed on one pod. A
/// trailing empty segment (`/a/`) and the root `/` stay valid.
#[test]
fn an_empty_segment_in_the_middle_is_refused() {
    assert!(refused(&set("/a//b")));
    assert!(refused(&set("//a")));
    assert!(refused(&subscribe("/a//**")));
    assert!(round_trip(&set("/a/")).is_ok());
    assert!(round_trip(&set("/")).is_ok());
    assert!(round_trip(&subscribe("/a/**")).is_ok());
}
