//! Key mapping and value layout, without a server.

use super::*;
use crate::subject::subscribe_interest;
use clasp_core::address::Address;

#[test]
fn keys_are_the_subject_tokens_with_a_kv_safe_escape() {
    assert_eq!(kv_key("/room/1/x").as_deref(), Some("room.1.x"));
    assert_eq!(kv_key("/a.b/c d").as_deref(), Some("a=2Eb.c=20d"));
    assert_eq!(kv_key("/x/=/y").as_deref(), Some("x.=3D.y"));
    // The root address is one empty segment, as on the bus.
    assert_eq!(kv_key("/").as_deref(), Some("="));
    assert_eq!(kv_key("no-slash"), None);
}

/// Every key passes the KV key rule, so no write is refused for its name.
#[test]
fn every_key_is_a_valid_kv_key() {
    let valid = |key: &str| {
        !key.is_empty()
            && !key.starts_with('.')
            && !key.ends_with('.')
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-/_=.".contains(&b))
    };
    for address in ["/", "/a", "/a/b", "/%/x", "/ü/ß", "/a b/c.d/e*f/g>h"] {
        let key = kv_key(address).unwrap_or_else(|| panic!("{address} has a key"));
        assert!(valid(&key), "{address} -> {key}");
    }
}

/// A held subject's filter matches its addresses' keys token for token, so
/// a read of a subject finds the values its subscribers would get.
#[test]
fn a_subject_filter_lines_up_with_its_keys() {
    for (pattern, address) in [
        ("/room/*", "/room/1"),
        ("/room/**", "/room/a.b/c"),
        ("/a b/*", "/a b/x"),
    ] {
        let interest = subscribe_interest("clasp", &Address::parse(pattern).unwrap());
        let filter = kv_filter("clasp", &interest.subjects[0]).unwrap();
        let key = kv_key(address).unwrap();
        assert!(filter_matches(&filter, &key), "{filter} must match {key}");
        assert_eq!(bucket_of(&filter), bucket_of(&key));
    }
    assert_eq!(kv_filter("clasp", "clasp.>").as_deref(), Some(">"));
    assert_eq!(kv_filter("clasp", "other.x"), None);
    assert_eq!(kv_filter("clasp", "clasp"), None);
}

/// NATS subject matching, for the test above.
fn filter_matches(filter: &str, key: &str) -> bool {
    let (mut f, mut k) = (filter.split('.'), key.split('.'));
    loop {
        match (f.next(), k.next()) {
            (Some(">"), Some(_)) => return true,
            (Some("*"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[test]
fn a_namespace_has_one_bucket_and_a_wildcard_has_all() {
    assert_eq!(bucket_of("room.1"), bucket_of("room.2.x"));
    assert!(bucket_of("room.1").unwrap() < KV_BUCKETS);
    assert_eq!(bucket_of("*.x"), None);
    assert_eq!(buckets_for(">").len(), KV_BUCKETS);
    assert_eq!(buckets_for("room.>").len(), 1);
    // The namespaces of a small app do not all land in one bucket.
    let spread: std::collections::HashSet<_> = ["chat", "room", "lights", "audio", "social", "fps"]
        .iter()
        .filter_map(|ns| bucket_of(ns))
        .collect();
    assert!(spread.len() > 3, "{spread:?}");
}

#[test]
fn values_roundtrip_and_order_by_revision_then_origin() {
    let value = KvValue {
        revision: 1_700_000_000_000_000,
        origin: "pod-a".into(),
        frame: Bytes::from_static(&[0x21, 1, 2, 3]),
        lock: None,
    };
    let encoded = value.encode().unwrap();
    assert_eq!(KvValue::decode(&encoded), Some(value.clone()));

    let later = KvValue {
        revision: value.revision + 1,
        ..value.clone()
    };
    let same_rev_higher_origin = KvValue {
        origin: "pod-b".into(),
        ..value.clone()
    };
    assert!(later.is_newer_than(&value));
    assert!(same_rev_higher_origin.is_newer_than(&value));
    assert!(!value.is_newer_than(&value));
    assert!(!value.is_newer_than(&later));
}

#[test]
fn malformed_values_do_not_decode() {
    let good = KvValue {
        revision: 7,
        origin: "p".into(),
        frame: Bytes::from_static(b"f"),
        lock: None,
    }
    .encode()
    .unwrap();
    let mut other_version = good.to_vec();
    other_version[0] = 3;
    let mut long_origin = good.to_vec();
    long_origin[9..11].copy_from_slice(&500u16.to_be_bytes());
    for bad in [
        Bytes::new(),
        good.slice(..10),
        Bytes::from(other_version),
        Bytes::from(long_origin),
    ] {
        assert_eq!(KvValue::decode(&bad), None, "{bad:?}");
    }
}

#[test]
fn a_locked_value_roundtrips_and_an_unlocked_one_keeps_format_1() {
    let unlocked = KvValue {
        revision: 9,
        origin: "pod-a".into(),
        frame: Bytes::from_static(b"frame"),
        lock: None,
    };
    let encoded = unlocked.encode().unwrap();
    assert_eq!(encoded[0], 1, "format 1 without a lock");

    let locked = KvValue {
        lock: Some(KvLock {
            holder: "session.pod".into(),
            until_ms: 1_700_000_000_000,
        }),
        ..unlocked.clone()
    };
    let encoded = locked.encode().unwrap();
    assert_eq!(encoded[0], 2, "format 2 with one");
    assert_eq!(
        &encoded[1..16],
        &unlocked.encode().unwrap()[1..16],
        "the revision and origin where format 1 has them"
    );
    assert_eq!(KvValue::decode(&encoded), Some(locked.clone()));
    assert!(
        !locked.is_newer_than(&unlocked),
        "the lock is not part of the order"
    );

    for cut in [12, 14, 20] {
        assert_eq!(KvValue::decode(&encoded.slice(..cut)), None, "cut at {cut}");
    }
}
