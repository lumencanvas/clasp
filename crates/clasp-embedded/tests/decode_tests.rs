//! Decoding what a full router sends: frames encoded by clasp-core, whole and
//! cut short at every byte.

use clasp_core::{codec, Message as Core, ParamValue, SetMessage, SnapshotMessage, Value as V};
use clasp_embedded::{decode_message, frame_payload, Client, Message, Value, ValueRef};

fn set(address: &str, value: V) -> Core {
    Core::Set(SetMessage {
        address: address.into(),
        value,
        revision: Some(7),
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn param(address: &str, value: V, writer: Option<&str>, timestamp: Option<u64>) -> ParamValue {
    ParamValue {
        address: address.into(),
        value,
        revision: 3,
        writer: writer.map(Into::into),
        timestamp,
    }
}

fn snapshot() -> Core {
    let map = V::Map([("k".to_string(), V::Array(vec![V::Int(1), V::Null]))].into());
    Core::Snapshot(SnapshotMessage {
        params: vec![
            param("/f", V::Float(0.5), Some("writer"), Some(9)),
            param("/map", map, None, None),
            param("/s", V::String("on".into()), Some("w"), None),
            param("/b", V::Bytes(vec![1, 2]), None, Some(1)),
            param("/i", V::Int(-4), None, None),
        ],
        correlation_id: Some(5),
    })
}

fn welcome() -> Core {
    Core::Welcome(clasp_core::WelcomeMessage {
        version: 1,
        session: "s1".into(),
        name: "Router".into(),
        features: vec!["param".into()],
        time: 1,
        token: None,
    })
}

#[test]
fn a_snapshot_fills_the_cache() {
    let frame = codec::encode(&snapshot()).unwrap();
    let mut client = Client::new();
    client.cache.set("/s", Value::Float(1.0));
    let Some(Message::Snapshot { params }) = client.process(&frame) else {
        panic!("expected a snapshot");
    };
    let params: Vec<_> = params.map(|p| (p.address, p.value)).collect();
    assert_eq!(
        params,
        [
            ("/f", ValueRef::Float(0.5)),
            ("/map", ValueRef::Nested),
            ("/s", ValueRef::Str("on")),
            ("/b", ValueRef::Bytes(&[1, 2])),
            ("/i", ValueRef::Int(-4)),
        ]
    );
    assert_eq!(client.get_cached("/f"), Some(Value::Float(0.5)));
    assert_eq!(client.get_cached("/i"), Some(Value::Int(-4)));
    // A string cannot be cached, and the number it replaced is gone.
    assert_eq!(client.get_cached("/s"), None);
}

#[test]
fn a_set_of_every_type_decodes() {
    let mut client = Client::new();
    for (value, expected) in [
        (V::Null, ValueRef::Null),
        (V::Bool(true), ValueRef::Bool(true)),
        (V::Int(-2), ValueRef::Int(-2)),
        (V::Float(1.5), ValueRef::Float(1.5)),
        (V::String("hi".into()), ValueRef::Str("hi")),
        (V::Bytes(vec![9]), ValueRef::Bytes(&[9])),
        (V::Array(vec![V::Int(1)]), ValueRef::Nested),
    ] {
        let frame = codec::encode(&set("/a", value)).unwrap();
        match client.process(&frame) {
            Some(Message::Set { address, value }) => {
                assert_eq!((address, value), ("/a", expected));
            }
            other => panic!("expected SET, got {other:?}"),
        }
        assert_eq!(client.get_cached("/a"), expected.to_value());
    }
}

/// The Arduino library sends 32-bit numbers.
#[test]
fn narrow_numbers_decode() {
    let int = [0x21, 0x04, 0, 2, b'/', b'a', 0xFF, 0xFF, 0xFF, 0xFE];
    let float = [0x21, 0x06, 0, 2, b'/', b'a', 0x3F, 0x80, 0, 0];
    for (payload, expected) in [(int, ValueRef::Int(-2)), (float, ValueRef::Float(1.0))] {
        match decode_message(&payload) {
            Some(Message::Set { value, .. }) => assert_eq!(value, expected),
            other => panic!("expected SET, got {other:?}"),
        }
    }
}

#[test]
fn no_prefix_of_a_frame_panics() {
    let messages = [
        welcome(),
        set("/a/b", V::String("text".into())),
        set("/a/b", V::Float(2.0)),
        snapshot(),
        Core::Error(clasp_core::ErrorMessage {
            code: 404,
            message: "no".into(),
            address: Some("/a".into()),
            correlation_id: Some(1),
        }),
        Core::Subscribe(clasp_core::SubscribeMessage {
            id: 1,
            pattern: "/a/**".into(),
            types: vec![],
            options: None,
        }),
        Core::Sync(clasp_core::SyncMessage {
            t1: 5,
            t2: Some(6),
            t3: Some(7),
        }),
        Core::Bundle(clasp_core::BundleMessage {
            timestamp: Some(1),
            messages: vec![set("/a", V::Int(1))],
        }),
        Core::Ping,
    ];
    for message in &messages {
        let frame = codec::encode(message).unwrap();
        let mut client = Client::new();
        for len in 0..frame.len() {
            let cut = &frame[..len];
            assert!(client.process(cut).is_none(), "{message:?} cut at {len}");
        }
        assert!(client.process(&frame).is_some(), "{message:?}");

        // Cut payloads with a header that agrees, and every length claim.
        let payload = frame_payload(&frame).unwrap();
        for len in 0..payload.len() {
            let mut short = vec![0x53, 1];
            short.extend_from_slice(&(len as u16).to_be_bytes());
            short.extend_from_slice(&payload[..len]);
            client.process(&short);
        }
        for i in 0..frame.len() {
            let mut bad = frame.to_vec();
            bad[i] = 0xFF;
            client.process(&bad);
        }
    }
}

#[test]
fn a_frame_timestamp_is_skipped_and_an_encrypted_frame_refused() {
    let message = set("/a", V::Int(1));
    let frame = codec::encode_with_options(&message, None, Some(123)).unwrap();
    assert!(matches!(
        Client::new().process(&frame),
        Some(Message::Set { address: "/a", .. })
    ));
    let mut encrypted = codec::encode(&message).unwrap().to_vec();
    encrypted[1] |= 0x10;
    assert!(Client::new().process(&encrypted).is_none());
}

#[test]
fn deep_nesting_is_refused() {
    let mut payload = vec![0x21, 0x0A, 0, 2, b'/', b'a'];
    for _ in 0..1000 {
        payload.extend_from_slice(&[0, 1, 0x0A]);
    }
    assert!(decode_message(&payload).is_none());
}

#[test]
fn sync_and_announce_read_the_right_bytes() {
    let sync = codec::encode(&Core::Sync(clasp_core::SyncMessage {
        t1: 5,
        t2: None,
        t3: None,
    }))
    .unwrap();
    assert!(matches!(
        decode_message(frame_payload(&sync).unwrap()),
        Some(Message::Sync { timestamp: 5 })
    ));
    let announce = codec::encode(&Core::Announce(clasp_core::AnnounceMessage {
        namespace: "/synth".into(),
        signals: vec![],
        meta: None,
    }))
    .unwrap();
    assert!(matches!(
        decode_message(frame_payload(&announce).unwrap()),
        Some(Message::Announce { signal_count: 0 })
    ));
}
