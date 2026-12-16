//! Reading a frame's message type without decoding the message.

use crate::frame::{FrameFlags, HEADER_SIZE, HEADER_SIZE_WITH_TS};
use crate::MAGIC_BYTE;

/// The message type code ([`super::msg`]) of an encoded frame, from the
/// first payload byte, without decoding the message: a caller that wants
/// one type can skip every other frame cheaply.
///
/// `None` when the type cannot be read that way: not a frame, too short,
/// an encrypted or compressed payload, or a legacy MessagePack one, whose
/// type is not in a fixed place. Decode those to find out.
pub fn peek_message_type(frame: &[u8]) -> Option<u8> {
    if frame.len() < HEADER_SIZE || frame[0] != MAGIC_BYTE {
        return None;
    }
    let flags = FrameFlags::from_byte(frame[1]);
    if !flags.is_binary_encoding() || flags.encrypted || flags.compressed {
        return None;
    }
    let header = if flags.has_timestamp {
        HEADER_SIZE_WITH_TS
    } else {
        HEADER_SIZE
    };
    frame.get(header).copied()
}

#[cfg(test)]
mod tests {
    use super::super::{encode, encode_with_options, msg};
    use super::*;
    use crate::{Message, PublishMessage, SetMessage, SignalType, Value};

    fn set() -> Message {
        Message::Set(SetMessage {
            address: "/a/b".into(),
            value: Value::Int(1),
            revision: Some(3),
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    #[test]
    fn reads_the_type_of_an_encoded_message() {
        assert_eq!(peek_message_type(&encode(&set()).unwrap()), Some(msg::SET));
        let publish = Message::Publish(PublishMessage {
            address: "/a/b".into(),
            signal: Some(SignalType::Event),
            value: Some(Value::Int(1)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        });
        assert_eq!(
            peek_message_type(&encode(&publish).unwrap()),
            Some(msg::PUBLISH)
        );
    }

    #[test]
    fn reads_past_a_timestamp() {
        let frame = encode_with_options(&set(), None, Some(1_234_567)).unwrap();
        assert_eq!(peek_message_type(&frame), Some(msg::SET));
    }

    #[test]
    fn says_nothing_it_cannot_read_from_a_fixed_place() {
        assert_eq!(peek_message_type(b""), None);
        assert_eq!(peek_message_type(b"S\x01\x00"), None, "too short");
        let mut frame = encode(&set()).unwrap().to_vec();
        frame[0] = b'X';
        assert_eq!(peek_message_type(&frame), None, "not a frame");
        let mut legacy = encode(&set()).unwrap().to_vec();
        legacy[1] &= !0x07;
        assert_eq!(peek_message_type(&legacy), None, "MessagePack payload");
        let mut encrypted = encode(&set()).unwrap().to_vec();
        encrypted[1] |= 0x10;
        assert_eq!(peek_message_type(&encrypted), None);
        assert_eq!(peek_message_type(b"S\x01\x00\x00"), None, "no payload");
    }
}
