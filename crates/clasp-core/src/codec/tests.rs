//! Tests for the binary codec (`codec.rs`).

use super::*;

#[test]
fn test_hello_roundtrip() {
    let msg = Message::Hello(HelloMessage {
        version: 1,
        name: "Test Client".to_string(),
        features: vec!["param".to_string(), "event".to_string()],
        capabilities: None,
        token: None,
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, frame) = decode(&encoded).unwrap();

    match decoded {
        Message::Hello(hello) => {
            assert_eq!(hello.version, 1);
            assert_eq!(hello.name, "Test Client");
            assert!(hello.features.contains(&"param".to_string()));
            assert!(hello.features.contains(&"event".to_string()));
        }
        _ => panic!("Expected Hello message"),
    }

    assert_eq!(frame.flags.qos, QoS::Fire);
    assert_eq!(frame.flags.version, 1); // binary encoding
}

/// `notfound` rides in the feature byte's spare low bit, which a 4.5
/// router never reads, and survives a round trip.
#[test]
fn hello_carries_the_notfound_feature_in_bit_0x01() {
    let msg = Message::Hello(HelloMessage {
        version: 1,
        name: "c".to_string(),
        features: vec!["param".to_string(), "notfound".to_string()],
        capabilities: None,
        token: None,
    });
    let encoded = encode(&msg).unwrap();
    // Frame header (4 bytes), then HELLO type, version, feature byte.
    assert_eq!(encoded[6], 0x80 | 0x01);
    match decode(&encoded).unwrap().0 {
        Message::Hello(hello) => assert_eq!(hello.features, vec!["param", "notfound"]),
        other => panic!("expected HELLO, got {other:?}"),
    }
}

/// `noack` takes the last spare bit, 0x02.
#[test]
fn hello_carries_the_noack_feature_in_bit_0x02() {
    let msg = Message::Hello(HelloMessage {
        version: 1,
        name: "c".to_string(),
        features: vec!["param".to_string(), "noack".to_string()],
        capabilities: None,
        token: None,
    });
    let encoded = encode(&msg).unwrap();
    assert_eq!(encoded[6], 0x80 | 0x02);
    match decode(&encoded).unwrap().0 {
        Message::Hello(hello) => assert_eq!(hello.features, vec!["param", "noack"]),
        other => panic!("expected HELLO, got {other:?}"),
    }
}

#[test]
fn test_set_roundtrip() {
    let msg = Message::Set(SetMessage {
        address: "/test/value".to_string(),
        value: Value::Float(0.75),
        revision: Some(42),
        lock: false,
        unlock: false,
        ttl: None,
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, frame) = decode(&encoded).unwrap();

    match decoded {
        Message::Set(set) => {
            assert_eq!(set.address, "/test/value");
            assert_eq!(set.value.as_f64(), Some(0.75));
            assert_eq!(set.revision, Some(42));
        }
        _ => panic!("Expected Set message"),
    }

    assert_eq!(frame.flags.qos, QoS::Confirm);
}

#[test]
fn test_set_size_reduction() {
    let msg = Message::Set(SetMessage {
        address: "/test/value".to_string(),
        value: Value::Float(0.5),
        revision: Some(1),
        lock: false,
        unlock: false,
        ttl: None,
    });

    // Binary encoding
    let binary_payload = encode_message(&msg).unwrap();

    // MessagePack encoding (named keys, legacy)
    let msgpack_payload = rmp_serde::to_vec_named(&msg).unwrap();

    println!("Binary payload: {} bytes", binary_payload.len());
    println!("MessagePack payload: {} bytes", msgpack_payload.len());

    // Binary encoding should be significantly smaller (target: ~32 bytes vs ~69 bytes)
    assert!(
        binary_payload.len() < msgpack_payload.len(),
        "Binary encoding ({}) should be smaller than MessagePack ({})",
        binary_payload.len(),
        msgpack_payload.len()
    );

    // Binary encoding should be at least 40% smaller
    let savings = 100 - (binary_payload.len() * 100 / msgpack_payload.len());
    println!("Size reduction: {}%", savings);
    assert!(
        savings >= 40,
        "Expected at least 40% size reduction, got {}%",
        savings
    );
}

#[test]
fn test_bundle_roundtrip() {
    let msg = Message::Bundle(BundleMessage {
        timestamp: Some(1000000),
        messages: vec![
            Message::Set(SetMessage {
                address: "/light/1".to_string(),
                value: Value::Float(1.0),
                revision: None,
                lock: false,
                unlock: false,
                ttl: None,
            }),
            Message::Set(SetMessage {
                address: "/light/2".to_string(),
                value: Value::Float(0.0),
                revision: None,
                lock: false,
                unlock: false,
                ttl: None,
            }),
        ],
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Bundle(bundle) => {
            assert_eq!(bundle.timestamp, Some(1000000));
            assert_eq!(bundle.messages.len(), 2);
        }
        _ => panic!("Expected Bundle message"),
    }
}

#[test]
fn test_value_types() {
    let values = vec![
        Value::Null,
        Value::Bool(true),
        Value::Int(42),
        Value::Float(1.25),
        Value::String("hello".to_string()),
        Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)]),
    ];

    for value in values {
        let msg = Message::Set(SetMessage {
            address: "/test".to_string(),
            value: value.clone(),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        });

        let encoded = encode(&msg).unwrap();
        let (decoded, _) = decode(&encoded).unwrap();

        match decoded {
            Message::Set(set) => {
                assert_eq!(set.value, value);
            }
            _ => panic!("Expected Set message"),
        }
    }
}

#[test]
fn test_backward_compat_v2_decode() {
    // Create a v2 MessagePack encoded message
    let msg = SetMessage {
        address: "/test/value".to_string(),
        value: Value::Float(0.5),
        revision: Some(1),
        lock: false,
        unlock: false,
        ttl: None,
    };

    // Encode as v2 (MessagePack with named keys)
    let v2_bytes = rmp_serde::to_vec_named(&Message::Set(msg.clone())).unwrap();

    // Should still decode correctly
    let decoded = decode_message(&v2_bytes).unwrap();

    match decoded {
        Message::Set(set) => {
            assert_eq!(set.address, "/test/value");
            assert_eq!(set.value.as_f64(), Some(0.5));
        }
        _ => panic!("Expected Set message"),
    }
}

#[test]
fn test_set_ttl_never() {
    // ttl=0 should roundtrip as Ttl::Never
    let msg = Message::Set(SetMessage {
        address: "/test/never".to_string(),
        value: Value::String("persist".to_string()),
        revision: None,
        lock: false,
        unlock: false,
        ttl: Some(Ttl::Never),
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Set(set) => {
            assert_eq!(set.ttl, Some(Ttl::Never));
        }
        _ => panic!("Expected Set message"),
    }
}

#[test]
fn test_set_ttl_absolute() {
    let msg = Message::Set(SetMessage {
        address: "/test/abs".to_string(),
        value: Value::Int(42),
        revision: None,
        lock: false,
        unlock: false,
        ttl: Some(Ttl::Absolute(1800)),
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Set(set) => {
            assert_eq!(set.ttl, Some(Ttl::Absolute(1800)));
        }
        _ => panic!("Expected Set message"),
    }
}

#[test]
fn test_set_ttl_sliding() {
    let msg = Message::Set(SetMessage {
        address: "/test/slide".to_string(),
        value: Value::Float(0.5),
        revision: None,
        lock: false,
        unlock: false,
        ttl: Some(Ttl::Sliding(35)),
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Set(set) => {
            assert_eq!(set.ttl, Some(Ttl::Sliding(35)));
        }
        _ => panic!("Expected Set message"),
    }
}

#[test]
fn test_set_ttl_absolute_zero_is_never() {
    // Raw binary 0x80000000 should NOT be produced by encode for Absolute(0).
    // If someone sends raw 0x80000000, it decodes as Absolute(0).
    // But Ttl::Never must encode as raw 0 and decode back as Never.
    let never = Message::Set(SetMessage {
        address: "/t".to_string(),
        value: Value::Null,
        revision: None,
        lock: false,
        unlock: false,
        ttl: Some(Ttl::Never),
    });

    let encoded = encode(&never).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Set(set) => {
            // Must decode as Never, not Absolute(0)
            assert_eq!(set.ttl, Some(Ttl::Never));
        }
        _ => panic!("Expected Set message"),
    }
}

#[test]
fn test_ping_pong() {
    let ping = encode(&Message::Ping).unwrap();
    let (decoded, _) = decode(&ping).unwrap();
    assert!(matches!(decoded, Message::Ping));

    let pong = encode(&Message::Pong).unwrap();
    let (decoded, _) = decode(&pong).unwrap();
    assert!(matches!(decoded, Message::Pong));
}

#[test]
fn test_publish_event() {
    let msg = Message::Publish(PublishMessage {
        address: "/cue/fire".to_string(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(Value::String("intro".to_string())),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: Some(1234567890),
        timeline: None,
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Publish(pub_msg) => {
            assert_eq!(pub_msg.address, "/cue/fire");
            assert_eq!(pub_msg.signal, Some(SignalType::Event));
            assert_eq!(pub_msg.timestamp, Some(1234567890));
        }
        _ => panic!("Expected Publish message"),
    }
}

#[test]
fn test_subscribe_roundtrip() {
    let msg = Message::Subscribe(SubscribeMessage {
        id: 42,
        pattern: "/lumen/scene/*/layer/**".to_string(),
        types: vec![SignalType::Param, SignalType::Stream],
        options: Some(SubscribeOptions {
            max_rate: Some(60),
            epsilon: Some(0.01),
            history: None,
            window: None,
            resume: None,
        }),
    });

    let encoded = encode(&msg).unwrap();
    let (decoded, _) = decode(&encoded).unwrap();

    match decoded {
        Message::Subscribe(sub) => {
            assert_eq!(sub.id, 42);
            assert_eq!(sub.pattern, "/lumen/scene/*/layer/**");
            assert!(sub.types.contains(&SignalType::Param));
            assert!(sub.types.contains(&SignalType::Stream));
            assert_eq!(sub.options.as_ref().unwrap().max_rate, Some(60));
        }
        _ => panic!("Expected Subscribe message"),
    }
}

#[test]
fn decode_never_panics_on_arbitrary_bytes() {
    // A malformed or truncated frame must decode to Ok or Err, never panic.
    // With panic = "abort" a panicking decoder would abort the whole process
    // on hostile input (a client frame, or a cross-pod bus frame). Sweep
    // many pseudo-random buffers through both decode entry points.
    for seed in [
        0x9e37_79b9_7f4a_7c15u64,
        0xd1b5_4a32_d192_ed03,
        0x1,
        0xffff_ffff_ffff_ffff,
    ] {
        let mut state = seed;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for len in 0..128usize {
            for _ in 0..120 {
                let bytes: Vec<u8> = (0..len).map(|_| (next() & 0xff) as u8).collect();
                // Both entry points must return without panicking
                // (decode() also drives the frame layer).
                let _ = decode_message(&bytes);
                let _ = decode(&bytes);
            }
        }
    }
}

#[test]
fn decode_message_rejects_truncated_bodies_without_panic() {
    // Every binary message type, given a deliberately short body, must be a
    // decode error rather than a panic (the inner-body underflow the frame
    // length check cannot catch).
    let types = [
        msg::HELLO,
        msg::WELCOME,
        msg::ANNOUNCE,
        msg::SUBSCRIBE,
        msg::UNSUBSCRIBE,
        msg::PUBLISH,
        msg::SET,
        msg::GET,
        msg::SNAPSHOT,
        msg::FEDERATION_SYNC,
        msg::REPLAY,
        msg::LOGGED,
        msg::BUNDLE,
        msg::SYNC,
        msg::ACK,
        msg::ERROR,
        msg::QUERY,
        msg::RESULT,
    ];
    for &t in &types {
        for body_len in 0..10usize {
            let mut bytes = vec![t];
            bytes.resize(1 + body_len, 0xff);
            // Must not panic; Ok or Err are both acceptable.
            let _ = decode_message(&bytes);
        }
    }
}

#[test]
fn decode_set_claiming_absent_revision_is_error_not_panic() {
    // SET, flags = has_rev set with NULL value type, empty address, but no
    // 8 bytes for the promised revision -> a clean error, never a panic.
    let bytes = vec![msg::SET, 0x80, 0x00, 0x00];
    assert!(
        decode_message(&bytes).is_err(),
        "a SET promising a revision it does not carry must be a decode error"
    );
}

#[test]
fn deeply_nested_array_value_is_rejected_not_overflowed() {
    // SET whose value is an array nested far past MAX_DECODE_DEPTH. Without
    // the depth cap this recurses the stack to a SIGABRT (panic = abort).
    let mut bytes = vec![msg::SET, val::ARRAY, 0x00, 0x00]; // SET, vtype ARRAY, empty addr
    for _ in 0..200 {
        bytes.extend_from_slice(&[0x00, 0x01, val::ARRAY]); // array(count=1, item=ARRAY)
    }
    bytes.extend_from_slice(&[0x00, 0x00]); // innermost empty array
    assert!(
        decode_message(&bytes).is_err(),
        "an over-nested array value must be a decode error, not a stack overflow"
    );
}

#[test]
fn deeply_nested_bundle_is_rejected_not_overflowed() {
    // A bundle wrapping a bundle wrapping ... far past MAX_DECODE_DEPTH.
    let mut inner = vec![msg::PING];
    for _ in 0..200 {
        let len = inner.len() as u16;
        let mut wrap = vec![msg::BUNDLE, 0x00, 0x00, 0x01]; // bundle, no-ts, count=1
        wrap.extend_from_slice(&len.to_be_bytes());
        wrap.extend_from_slice(&inner);
        inner = wrap;
    }
    assert!(
        decode_message(&inner).is_err(),
        "an over-nested bundle must be a decode error, not a stack overflow"
    );
}

#[test]
fn msgpack_depth_check_allows_shallow_rejects_deep() {
    // Shallow fixmap(1){ "": nil } is allowed.
    assert!(!msgpack_exceeds_depth(
        &[0x81, 0xa0, 0xc0],
        MAX_DECODE_DEPTH
    ));
    // 200 nested fixmaps are rejected before rmp-serde recurses on them.
    let mut deep = vec![0xc0];
    for _ in 0..200 {
        let mut wrap = vec![0x81, 0xa0];
        wrap.extend_from_slice(&deep);
        deep = wrap;
    }
    assert!(msgpack_exceeds_depth(&deep, MAX_DECODE_DEPTH));
    // ...and routed through the public decoder it is a clean error.
    assert!(
        decode_message(&deep).is_err(),
        "an over-nested msgpack frame must be a decode error, not a stack overflow"
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn chat_publish() -> PublishMessage {
    PublishMessage {
        address: "/chat/a".into(),
        signal: Some(SignalType::Event),
        value: Some(Value::String("hi".into())),
        payload: None,
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: Some(99),
        timeline: None,
    }
}

/// Bytes from the 4.5 encoder. Options without `resume` must not change.
#[test]
fn subscribe_options_without_resume_keep_their_bytes() {
    let msg = Message::Subscribe(SubscribeMessage {
        id: 7,
        pattern: "/chat/**".into(),
        types: vec![SignalType::Event],
        options: Some(SubscribeOptions {
            max_rate: Some(30),
            history: Some(5),
            window: Some(2),
            ..Default::default()
        }),
    });
    assert_eq!(
        hex(&encode_message(&msg).unwrap()),
        "100000000700082f636861742f2a2a020d0000001e0000000500000002"
    );
}

#[test]
fn subscribe_resume_round_trips() {
    for options in [
        SubscribeOptions {
            resume: Some(0),
            ..Default::default()
        },
        SubscribeOptions {
            resume: Some(u64::MAX - 1),
            max_rate: Some(30),
            epsilon: Some(0.5),
            history: Some(5),
            window: Some(2),
        },
    ] {
        let msg = Message::Subscribe(SubscribeMessage {
            id: 7,
            pattern: "/chat/**".into(),
            types: vec![],
            options: Some(options.clone()),
        });
        match decode_message(&encode_message(&msg).unwrap()).unwrap() {
            Message::Subscribe(sub) => {
                let got = sub.options.expect("options survive");
                assert_eq!(got.resume, options.resume);
                assert_eq!(got.max_rate, options.max_rate);
                assert_eq!(got.epsilon, options.epsilon);
                assert_eq!(got.history, options.history);
                assert_eq!(got.window, options.window);
            }
            other => panic!("expected Subscribe, got {other:?}"),
        }
    }
}

/// A 4.5 decoder reads the option bits it knows and ignores the rest, so
/// `resume` goes last: the known options keep their offsets.
#[test]
fn resume_is_written_after_the_older_options() {
    let msg = Message::Subscribe(SubscribeMessage {
        id: 7,
        pattern: "/chat/**".into(),
        types: vec![SignalType::Event],
        options: Some(SubscribeOptions {
            max_rate: Some(30),
            history: Some(5),
            window: Some(2),
            resume: Some(0x0102030405060708),
            ..Default::default()
        }),
    });
    assert_eq!(
        hex(&encode_message(&msg).unwrap()),
        "100000000700082f636861742f2a2a021d0000001e00000005000000020102030405060708"
    );
}

/// LOGGED is the log sequence followed by a PUBLISH body without its
/// type byte.
#[test]
fn logged_is_a_sequence_and_a_publish_body() {
    let msg = Message::Logged(LoggedMessage {
        seq: 0x0a0b,
        publish: chat_publish(),
    });
    let bytes = encode_message(&msg).unwrap();
    let publish = encode_message(&Message::Publish(chat_publish())).unwrap();
    assert_eq!(
        hex(&bytes),
        format!("250000000000000a0b{}", hex(&publish[1..]))
    );
    match decode_message(&bytes).unwrap() {
        Message::Logged(logged) => {
            assert_eq!(logged.seq, 0x0a0b);
            assert_eq!(logged.publish.address, "/chat/a");
            assert_eq!(logged.publish.signal, Some(SignalType::Event));
            assert_eq!(logged.publish.value, Some(Value::String("hi".into())));
            assert_eq!(logged.publish.timestamp, Some(99));
        }
        other => panic!("expected Logged, got {other:?}"),
    }
}

#[test]
fn logged_survives_a_frame() {
    let msg = Message::Logged(LoggedMessage {
        seq: 5,
        publish: chat_publish(),
    });
    match decode(&encode(&msg).unwrap()).unwrap().0 {
        Message::Logged(logged) => assert_eq!(logged.seq, 5),
        other => panic!("expected Logged, got {other:?}"),
    }
}

#[test]
fn truncated_logged_is_an_error() {
    let bytes = encode_message(&Message::Logged(LoggedMessage {
        seq: 5,
        publish: chat_publish(),
    }))
    .unwrap();
    for len in 1..10 {
        assert!(decode_message(&bytes[..len]).is_err(), "length {len}");
    }
}

/// WELCOME carries its features as bits; "resume" is bit 0x02, which a
/// decoder that predates it ignores. The other bits are unchanged.
#[test]
fn welcome_carries_the_resume_feature() {
    let welcome = |features: &[&str]| {
        Message::Welcome(WelcomeMessage {
            version: 1,
            session: "s".into(),
            name: "r".into(),
            features: features.iter().map(|f| f.to_string()).collect(),
            time: 0,
            token: None,
        })
    };
    let bytes = encode_message(&welcome(&["param", "event", "resume"])).unwrap();
    assert_eq!(bytes[2], 0x80 | 0x40 | 0x02);
    match decode_message(&bytes).unwrap() {
        Message::Welcome(w) => assert_eq!(w.features, vec!["param", "event", "resume"]),
        other => panic!("expected Welcome, got {other:?}"),
    }
    let old = encode_message(&welcome(&["param", "event"])).unwrap();
    assert_eq!(old[2], 0x80 | 0x40);
}
