//! The correlation id that may end a GET or SNAPSHOT, and the WELCOME
//! `getid` bit that says a router echoes it. A message without an id is
//! encoded byte for byte as 4.5 encodes it.

use super::*;

fn get(correlation_id: Option<u32>) -> Message {
    Message::Get(GetMessage {
        address: "/a".to_string(),
        correlation_id,
    })
}

fn snapshot(correlation_id: Option<u32>) -> Message {
    Message::Snapshot(SnapshotMessage {
        params: vec![ParamValue {
            address: "/a".to_string(),
            value: Value::Int(1),
            revision: 2,
            writer: None,
            timestamp: None,
        }],
        correlation_id,
    })
}

#[test]
fn a_get_without_an_id_is_encoded_as_in_4_5() {
    assert_eq!(
        encode_payload(&get(None)).unwrap(),
        vec![msg::GET, 0, 2, b'/', b'a']
    );
}

#[test]
fn a_get_with_an_id_ends_with_flags_and_the_id() {
    let bytes = encode_payload(&get(Some(0x0102_0304))).unwrap();
    assert_eq!(&bytes[..5], &[msg::GET, 0, 2, b'/', b'a']);
    assert_eq!(&bytes[5..], &[0x01, 1, 2, 3, 4]);
    match decode_payload(&bytes).unwrap() {
        Message::Get(get) => {
            assert_eq!(get.address, "/a");
            assert_eq!(get.correlation_id, Some(0x0102_0304));
        }
        other => panic!("expected GET, got {other:?}"),
    }
}

#[test]
fn a_snapshot_without_an_id_is_encoded_as_in_4_5() {
    let bytes = encode_payload(&snapshot(None)).unwrap();
    // type, count, address, vtype, value, revision, opt flags: nothing after.
    let param_end = 1 + 2 + 4 + 1 + 8 + 8 + 1;
    assert_eq!(bytes.len(), param_end, "{bytes:?}");
    match decode_payload(&bytes).unwrap() {
        Message::Snapshot(snapshot) => assert_eq!(snapshot.correlation_id, None),
        other => panic!("expected SNAPSHOT, got {other:?}"),
    }
}

#[test]
fn a_snapshot_with_an_id_round_trips() {
    let bytes = encode_payload(&snapshot(Some(7))).unwrap();
    match decode_payload(&bytes).unwrap() {
        Message::Snapshot(snapshot) => {
            assert_eq!(snapshot.correlation_id, Some(7));
            assert_eq!(snapshot.params.len(), 1);
            assert_eq!(snapshot.params[0].value, Value::Int(1));
        }
        other => panic!("expected SNAPSHOT, got {other:?}"),
    }
}

/// A flag byte that promises an id the frame does not hold is an error,
/// not a panic and not a missing id.
#[test]
fn a_cut_off_id_is_refused() {
    let mut bytes = encode_payload(&get(Some(9))).unwrap();
    bytes.truncate(bytes.len() - 2);
    assert!(decode_payload(&bytes).is_err());
    let mut bytes = encode_payload(&snapshot(Some(9))).unwrap();
    bytes.truncate(bytes.len() - 1);
    assert!(decode_payload(&bytes).is_err());
}

/// An id inside a BUNDLE stays with its message.
#[test]
fn an_id_survives_a_bundle() {
    let bundle = Message::Bundle(BundleMessage {
        timestamp: None,
        messages: vec![get(Some(5)), get(None)],
    });
    match decode(&encode(&bundle).unwrap()).unwrap().0 {
        Message::Bundle(bundle) => {
            let ids: Vec<_> = bundle
                .messages
                .iter()
                .map(|m| match m {
                    Message::Get(get) => get.correlation_id,
                    other => panic!("expected GET, got {other:?}"),
                })
                .collect();
            assert_eq!(ids, vec![Some(5), None]);
        }
        other => panic!("expected BUNDLE, got {other:?}"),
    }
}

/// `getid` takes WELCOME's spare low bit, which a 4.5 decoder ignores.
#[test]
fn welcome_carries_getid_in_bit_0x01() {
    let welcome = Message::Welcome(WelcomeMessage {
        version: 1,
        session: "s".to_string(),
        name: "r".to_string(),
        features: vec!["param".to_string(), "getid".to_string()],
        time: 0,
        token: None,
    });
    let bytes = encode_payload(&welcome).unwrap();
    assert_eq!(bytes[2], 0x80 | 0x01);
    match decode_payload(&bytes).unwrap() {
        Message::Welcome(welcome) => assert_eq!(welcome.features, vec!["param", "getid"]),
        other => panic!("expected WELCOME, got {other:?}"),
    }
}
