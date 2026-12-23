//! CLASP Binary Codec
//!
//! Efficient binary encoding for all CLASP messages.
//! Backward compatible: can decode v2 MessagePack frames.
//!
//! # Performance
//!
//! Compared to v2 (MessagePack with named keys):
//! - SET message: 69 bytes → 32 bytes (54% smaller)
//! - Encoding speed: ~10M msg/s (vs 1.8M)
//! - Decoding speed: ~12M msg/s (vs 1.5M)

use crate::types::*;
use crate::{Error, Frame, QoS, Result};
use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::collections::HashMap;

/// Encoding version (1 = binary encoding, 0 = MessagePack legacy)
pub const ENCODING_VERSION: u8 = 1;

mod decode;
mod encode;
mod msgpack;
mod peek;
mod read;
mod value;

use decode::decode_v3_binary;
use encode::encode_message_to_buf;
use msgpack::{decode_v2_msgpack, is_msgpack_map};
pub use peek::{peek_message_type, peek_publish_signal};
#[cfg(test)]
use {msgpack::msgpack_exceeds_depth, value::MAX_DECODE_DEPTH};

/// Message type codes
pub mod msg {
    pub const HELLO: u8 = 0x01;
    pub const WELCOME: u8 = 0x02;
    pub const ANNOUNCE: u8 = 0x03;
    pub const SUBSCRIBE: u8 = 0x10;
    pub const UNSUBSCRIBE: u8 = 0x11;
    pub const PUBLISH: u8 = 0x20;
    pub const SET: u8 = 0x21;
    pub const GET: u8 = 0x22;
    pub const SNAPSHOT: u8 = 0x23;
    pub const FEDERATION_SYNC: u8 = 0x04;
    pub const REPLAY: u8 = 0x24;
    pub const LOGGED: u8 = 0x25;
    pub const BUNDLE: u8 = 0x30;
    pub const SYNC: u8 = 0x40;
    pub const PING: u8 = 0x41;
    pub const PONG: u8 = 0x42;
    pub const ACK: u8 = 0x50;
    pub const ERROR: u8 = 0x51;
    pub const QUERY: u8 = 0x60;
    pub const RESULT: u8 = 0x61;
}

/// Value type codes for efficient binary encoding
pub mod val {
    pub const NULL: u8 = 0x00;
    pub const BOOL: u8 = 0x01;
    pub const I8: u8 = 0x02;
    pub const I16: u8 = 0x03;
    pub const I32: u8 = 0x04;
    pub const I64: u8 = 0x05;
    pub const F32: u8 = 0x06;
    pub const F64: u8 = 0x07;
    pub const STRING: u8 = 0x08;
    pub const BYTES: u8 = 0x09;
    pub const ARRAY: u8 = 0x0A;
    pub const MAP: u8 = 0x0B;
}

/// Signal type codes
pub mod sig {
    pub const PARAM: u8 = 0;
    pub const EVENT: u8 = 1;
    pub const STREAM: u8 = 2;
    pub const GESTURE: u8 = 3;
    pub const TIMELINE: u8 = 4;
}

/// Gesture phase codes
pub mod phase {
    pub const START: u8 = 0;
    pub const MOVE: u8 = 1;
    pub const END: u8 = 2;
    pub const CANCEL: u8 = 3;
}

// ============================================================================
// PUBLIC API
// ============================================================================

/// Encode a message to binary format
#[inline]
pub fn encode_message(message: &Message) -> Result<Bytes> {
    // Pre-allocate based on expected message size
    let capacity = estimate_message_size(message);
    let mut buf = BytesMut::with_capacity(capacity);
    encode_message_to_buf(&mut buf, message)?;
    Ok(buf.freeze())
}

/// Estimate message size for pre-allocation (avoids realloc)
#[inline]
fn estimate_message_size(msg: &Message) -> usize {
    match msg {
        Message::Set(m) => {
            2 + 2
                + m.address.len()
                + 9
                + if m.revision.is_some() { 8 } else { 0 }
                + if m.ttl.is_some() { 4 } else { 0 }
        }
        Message::Publish(m) => 2 + 2 + m.address.len() + 16,
        Message::Hello(m) => 4 + m.name.len() + 2,
        Message::Welcome(m) => 12 + m.name.len() + m.session.len() + 4,
        Message::Subscribe(m) => 6 + m.pattern.len() + 16,
        Message::Bundle(m) => 12 + m.messages.len() * 48,
        Message::Replay(m) => 4 + m.pattern.len() + 20,
        Message::Logged(m) => 2 + 8 + 2 + m.publish.address.len() + 16,
        Message::FederationSync(m) => {
            4 + m.patterns.iter().map(|p| 2 + p.len()).sum::<usize>() + m.revisions.len() * 12 + 16
        }
        Message::Ping | Message::Pong => 5, // Just frame header
        _ => 64,                            // Default for less common messages
    }
}

/// Decode a message - auto-detects MessagePack (legacy) vs binary encoding.
///
/// A message bound for a router whose addresses or patterns exceed the
/// limits in [`crate::limits`] is refused with [`Error::InvalidAddress`].
#[inline]
pub fn decode_message(bytes: &[u8]) -> Result<Message> {
    if bytes.is_empty() {
        return Err(Error::BufferTooSmall { needed: 1, have: 0 });
    }

    let first = bytes[0];

    // Binary encoded messages start with known message type codes (0x01-0x61)
    // v2 MessagePack maps start with 0x80-0x8F (fixmap) or 0xDE-0xDF (map16/map32)
    let message = if is_msgpack_map(first) {
        // Legacy v2 format - use rmp-serde
        decode_v2_msgpack(bytes)
    } else {
        // Binary encoding format
        decode_v3_binary(bytes)
    }?;
    crate::limits::check_inbound(&message)?;
    Ok(message)
}

/// Decode a frame without the address limits [`decode`] applies. A router
/// uses it for what clients send: it adds the leading `/` an address was
/// sent without ([`crate::limits::add_leading_slashes`]) and then applies
/// [`crate::limits::check_inbound`] itself. A client uses it for what a
/// router sends, which the limits do not cover: an address stored before
/// them, or one given back without the slash the client left off.
pub fn decode_without_limits(bytes: &[u8]) -> Result<(Message, Frame)> {
    let frame = Frame::decode(bytes)?;
    let payload = &frame.payload;
    if payload.is_empty() {
        return Err(Error::BufferTooSmall { needed: 1, have: 0 });
    }
    let message = if is_msgpack_map(payload[0]) {
        decode_v2_msgpack(payload)
    } else {
        decode_v3_binary(payload)
    }?;
    Ok((message, frame))
}

/// Encode a message into a complete frame (binary encoding)
#[inline]
pub fn encode(message: &Message) -> Result<Bytes> {
    let payload = encode_message(message)?;
    let mut frame = Frame::new(payload).with_qos(message.default_qos());
    frame.flags.version = 1; // binary encoding (1 = binary, 0 = MessagePack legacy)
    frame.encode()
}

/// Encode a message with options (binary encoding)
pub fn encode_with_options(
    message: &Message,
    qos: Option<QoS>,
    timestamp: Option<u64>,
) -> Result<Bytes> {
    let payload = encode_message(message)?;
    let mut frame = Frame::new(payload);
    frame.flags.version = 1; // binary encoding (1 = binary, 0 = MessagePack legacy)

    if let Some(qos) = qos {
        frame = frame.with_qos(qos);
    } else {
        frame = frame.with_qos(message.default_qos());
    }

    if let Some(ts) = timestamp {
        frame = frame.with_timestamp(ts);
    }

    frame.encode()
}

/// Decode a frame and extract the message
#[inline]
pub fn decode(bytes: &[u8]) -> Result<(Message, Frame)> {
    let frame = Frame::decode(bytes)?;
    let message = decode_message(&frame.payload)?;
    Ok((message, frame))
}

/// Helper to encode just the message payload (without frame) - binary encoding
pub fn encode_payload(message: &Message) -> Result<Vec<u8>> {
    let bytes = encode_message(message)?;
    Ok(bytes.to_vec())
}

/// Helper to decode just a message payload (without frame)
pub fn decode_payload(bytes: &[u8]) -> Result<Message> {
    decode_message(bytes)
}

#[cfg(test)]
mod correlation_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timeline_tests;
