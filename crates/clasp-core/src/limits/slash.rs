//! The leading `/` of an address or pattern sent without one.
//!
//! A 4.x router took `a/b` in a SET, PUBLISH or GET (it refused it in a
//! SUBSCRIBE), and apps written for it, or from examples that left the
//! slash off, send such addresses. A router adds the `/` with
//! [`add_leading_slashes`] before it applies
//! [`check_inbound`](super::check_inbound), so its store, scopes and
//! subscriptions see one spelling, and gives the client back the spelling
//! it used. Every other decoder refuses them.

use crate::Message;

/// Whether `address` lacks the leading `/` a router adds. An empty address
/// does not: it is refused.
pub fn lacks_leading_slash(address: &str) -> bool {
    !address.is_empty() && !address.starts_with('/')
}

/// Call `f` on each address and pattern of a message bound for a router
/// that a client may send without its slash. ANNOUNCE and FEDERATION_SYNC,
/// which only 5.0 devices and routers send, keep the strict rule.
fn each_address(message: &mut Message, f: &mut impl FnMut(&mut String)) {
    match message {
        Message::Set(m) => f(&mut m.address),
        Message::Get(m) => f(&mut m.address),
        Message::Publish(m) => f(&mut m.address),
        Message::Subscribe(m) => f(&mut m.pattern),
        Message::Query(m) => f(&mut m.pattern),
        Message::Replay(m) => f(&mut m.pattern),
        Message::Bundle(m) => m.messages.iter_mut().for_each(|m| each_address(m, f)),
        _ => {}
    }
}

/// Whether a message bound for a router has an address or pattern without
/// its leading `/`.
pub fn needs_leading_slashes(message: &Message) -> bool {
    match message {
        Message::Set(m) => lacks_leading_slash(&m.address),
        Message::Get(m) => lacks_leading_slash(&m.address),
        Message::Publish(m) => lacks_leading_slash(&m.address),
        Message::Subscribe(m) => lacks_leading_slash(&m.pattern),
        Message::Query(m) => lacks_leading_slash(&m.pattern),
        Message::Replay(m) => lacks_leading_slash(&m.pattern),
        Message::Bundle(m) => m.messages.iter().any(needs_leading_slashes),
        _ => false,
    }
}

/// Add the leading `/` to each address and pattern of a message bound for
/// a router that lacks one. Returns whether any was added.
pub fn add_leading_slashes(message: &mut Message) -> bool {
    let mut added = false;
    each_address(message, &mut |address| {
        if lacks_leading_slash(address) {
            address.insert(0, '/');
            added = true;
        }
    });
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BundleMessage, GetMessage, SetMessage, SubscribeMessage, Value};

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

    #[test]
    fn adds_the_slash_where_it_is_missing_and_only_there() {
        let mut bundle = Message::Bundle(BundleMessage {
            timestamp: None,
            messages: vec![set("a/b"), set("/c")],
        });
        assert!(needs_leading_slashes(&bundle));
        assert!(add_leading_slashes(&mut bundle));
        assert!(!needs_leading_slashes(&bundle));
        let Message::Bundle(bundle) = bundle else {
            unreachable!()
        };
        let addresses: Vec<_> = bundle
            .messages
            .iter()
            .map(|m| match m {
                Message::Set(s) => s.address.as_str(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(addresses, ["/a/b", "/c"]);
    }

    #[test]
    fn covers_patterns_and_gets() {
        let mut sub = Message::Subscribe(SubscribeMessage {
            id: 1,
            pattern: "**".to_string(),
            types: vec![],
            options: None,
        });
        assert!(add_leading_slashes(&mut sub));
        assert!(matches!(&sub, Message::Subscribe(s) if s.pattern == "/**"));
        let mut get = Message::Get(GetMessage {
            address: "x".to_string(),
            correlation_id: None,
        });
        assert!(add_leading_slashes(&mut get));
        assert!(matches!(&get, Message::Get(g) if g.address == "/x"));
    }

    /// An empty address is refused by the limits, not turned into `/`.
    #[test]
    fn leaves_an_empty_address_alone() {
        let mut empty = set("");
        assert!(!needs_leading_slashes(&empty));
        assert!(!add_leading_slashes(&mut empty));
        assert!(crate::limits::check_inbound(&empty).is_err());
    }

    #[test]
    fn the_decoder_without_limits_keeps_the_address_as_sent() {
        let frame = crate::codec::encode(&set("a/b")).unwrap();
        assert!(crate::codec::decode(&frame).is_err());
        let (message, _) = crate::codec::decode_without_limits(&frame).unwrap();
        assert!(matches!(message, Message::Set(s) if s.address == "a/b"));
    }
}
