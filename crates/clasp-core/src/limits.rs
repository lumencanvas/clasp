//! Limits on addresses and patterns, and the leading `/` they all need.
//!
//! Matching, scope checks, the state store and the subscription trie all
//! cost time and memory in proportion to an address's length, its segments
//! and, for patterns, its `**` wildcards. These limits bound that cost for
//! anything a client can send. The codec applies them to every message
//! bound for a router when it decodes one (WebSocket, QUIC, TCP and
//! federation, binary and legacy MessagePack), and the MQTT and OSC
//! adapters apply [`check_address`] to the topics and OSC addresses they
//! turn into CLASP addresses.
//!
//! Messages a router sends (SNAPSHOT, RESULT, WELCOME, ACK, ERROR) are not
//! checked, so a client never drops a snapshot because a relay holds a
//! value written before these limits existed.

use crate::{Error, Message, Result};

mod osc;
mod slash;
pub use osc::{osc_nesting_within, MAX_OSC_BUNDLE_DEPTH};
pub use slash::{add_leading_slashes, lacks_leading_slash, needs_leading_slashes};

/// Longest address or pattern, in bytes.
pub const MAX_ADDRESS_BYTES: usize = 1024;

/// Most `/`-separated segments in an address or pattern.
pub const MAX_SEGMENTS: usize = 64;

/// Most `**` wildcards in a pattern, counting `**` inside a segment.
pub const MAX_DOUBLE_WILDCARDS: usize = 8;

/// Check one address or pattern against the limits. It must also start
/// with `/` (a router adds a missing one first, see [`add_leading_slashes`]): the subscription trie looks up `a/b` as `/a/b` while the state
/// store and scopes keep them apart. And it may have no empty segment but
/// a trailing one, as [`Address::parse`](crate::Address::parse) requires:
/// the cluster bus cannot carry `/a//b`.
pub fn check_address(address: &str) -> Result<()> {
    if !address.starts_with('/') {
        return Err(Error::InvalidAddress(
            "address must start with '/'".to_string(),
        ));
    }
    if address.len() > MAX_ADDRESS_BYTES {
        return Err(Error::InvalidAddress(format!(
            "address is {} bytes, the limit is {MAX_ADDRESS_BYTES}",
            address.len()
        )));
    }
    // As `Address::parse`: no empty segment, except a trailing one (`/a/`).
    if address[1..].split('/').rev().skip(1).any(str::is_empty) {
        return Err(Error::InvalidAddress(
            "address has an empty segment".to_string(),
        ));
    }
    let segments = address.trim_start_matches('/').split('/').count();
    if segments > MAX_SEGMENTS {
        return Err(Error::InvalidAddress(format!(
            "address has {segments} segments, the limit is {MAX_SEGMENTS}"
        )));
    }
    let wildcards = address.matches("**").count();
    if wildcards > MAX_DOUBLE_WILDCARDS {
        return Err(Error::InvalidAddress(format!(
            "pattern has {wildcards} `**` wildcards, the limit is {MAX_DOUBLE_WILDCARDS}"
        )));
    }
    Ok(())
}

/// Check every address and pattern in a message bound for a router.
/// Messages a router sends pass unchecked (see the module docs).
pub fn check_inbound(message: &Message) -> Result<()> {
    match message {
        Message::Set(m) => check_address(&m.address),
        Message::Get(m) => check_address(&m.address),
        Message::Publish(m) => check_address(&m.address),
        Message::Subscribe(m) => check_address(&m.pattern),
        Message::Query(m) => check_address(&m.pattern),
        Message::Replay(m) => check_address(&m.pattern),
        Message::Announce(m) => {
            check_address(&m.namespace)?;
            m.signals.iter().try_for_each(|s| check_address(&s.address))
        }
        Message::FederationSync(m) => {
            m.patterns.iter().try_for_each(|p| check_address(p))?;
            m.revisions.keys().try_for_each(|a| check_address(a))
        }
        Message::Bundle(m) => m.messages.iter().try_for_each(check_inbound),
        Message::Hello(_)
        | Message::Welcome(_)
        | Message::Unsubscribe(_)
        | Message::Snapshot(_)
        | Message::Logged(_)
        | Message::Sync(_)
        | Message::Ping
        | Message::Pong
        | Message::Ack(_)
        | Message::Error(_)
        | Message::Result(_) => Ok(()),
    }
}
