//! What the client and the mini-router send, read back by clasp-core.

use clasp_core::{codec, Message as Core, Value as V};
use clasp_embedded::{Client, Value};

#[test]
fn a_string_can_be_set() {
    let mut client = Client::new();
    match codec::decode(client.prepare_set("/status", "online"))
        .unwrap()
        .0
    {
        Core::Set(set) => assert_eq!(set.value, V::String("online".into())),
        other => panic!("expected SET, got {other:?}"),
    }
}

/// A router keeps one subscription per id.
#[test]
fn each_subscription_has_its_own_id() {
    let mut client = Client::new();
    let mut ids = Vec::new();
    for pattern in ["/a", "/b/**"] {
        match codec::decode(client.prepare_subscribe(pattern)).unwrap().0 {
            Core::Subscribe(sub) => {
                assert_eq!(sub.pattern, pattern);
                ids.push(sub.id);
            }
            other => panic!("expected SUBSCRIBE, got {other:?}"),
        }
    }
    assert_ne!(ids[0], ids[1]);
}

/// Every size up to one that fits: whole and decodable, or nothing.
#[test]
fn a_message_that_does_not_fit_is_not_sent_in_part() {
    let address = "/a/long/address";
    let mut whole = 0;
    for size in 0..64 {
        let mut buf = vec![0; size];
        for n in [
            clasp_embedded::encode_set_frame(&mut buf, address, Value::Float(1.0)),
            clasp_embedded::encode_hello_frame(&mut buf, address),
            clasp_embedded::encode_subscribe_frame(&mut buf, 1, address),
        ] {
            assert!(n <= size);
            whole += usize::from(n > 0);
        }
        let n = clasp_embedded::encode_set_frame(&mut buf, address, Value::Float(1.0));
        assert!(n == 0 || codec::decode(&buf[..n]).is_ok());
    }
    assert!(whole > 0);
    assert!(Client::new()
        .prepare_set(&"x".repeat(300), Value::Null)
        .is_empty());
}

#[cfg(feature = "server")]
mod router {
    use super::*;
    use clasp_embedded::server::MiniRouter;
    use clasp_embedded::{encode_hello_frame, encode_set_frame, encode_subscribe_frame};

    #[test]
    fn welcome_is_complete() {
        let mut hello = [0u8; 64];
        let n = encode_hello_frame(&mut hello, "dev");
        let mut router = MiniRouter::new();
        let welcome = router.process(0, &hello[..n]).unwrap();
        // The token's length is sent even when there is no token: readers,
        // clasp-core and the Python client among them, expect it.
        assert!(welcome.ends_with(b"MiniRouter\0\0"));
        match codec::decode(welcome).unwrap().0 {
            Core::Welcome(w) => assert_eq!((w.name.as_str(), w.token), ("MiniRouter", None)),
            other => panic!("expected WELCOME, got {other:?}"),
        }
    }

    #[test]
    fn a_second_hello_is_not_a_second_session() {
        let mut hello = [0u8; 64];
        let n = encode_hello_frame(&mut hello, "dev");
        let mut router = MiniRouter::new();
        router.process(0, &hello[..n]);
        router.process(0, &hello[..n]);
        assert_eq!(router.session_count(), 1);
    }

    #[test]
    fn no_prefix_of_a_frame_panics() {
        let mut router = MiniRouter::new();
        let mut buf = [0u8; 128];
        for frame in 0..3 {
            let n = match frame {
                0 => encode_hello_frame(&mut buf, "dev"),
                1 => encode_subscribe_frame(&mut buf, 1, "/a/**"),
                _ => encode_set_frame(&mut buf, "/a/b", "text"),
            };
            for len in 0..n {
                assert!(router.process(0, &buf[..len]).is_none());
            }
            router.process(0, &buf[..n]);
        }
        assert_eq!(router.get_broadcast_targets("/a/b", 1).count, 1);
    }

    #[test]
    fn a_string_replaces_the_number_before_it() {
        let mut router = MiniRouter::new();
        router.set("/a", Value::Int(1));
        let mut buf = [0u8; 64];
        let n = encode_set_frame(&mut buf, "/a", "text");
        router.process(0, &buf[..n]);
        assert_eq!(router.get("/a"), None);
    }
}
