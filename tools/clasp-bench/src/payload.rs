//! What a publisher sends: its id, a sequence number and the send time, so
//! a subscriber in the same process can measure latency and find gaps.

use clasp_core::{Message, PublishMessage, SetMessage, SignalType, Value};

use crate::scenario::Signal;

/// One message as a subscriber sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub publisher: u32,
    pub seq: u64,
    /// Nanoseconds since the run's clock started.
    pub sent_ns: u64,
    /// The router (index into the scenario's routers) the publisher was
    /// connected to when it sent this.
    pub router: u32,
    /// The run that sent it. A router that keeps params (in the cluster's
    /// buckets, across restarts) can hand a subscriber a value an earlier
    /// run left at the same address, with that run's sequence numbers.
    pub run: u32,
}

/// The message `publisher` sends as number `seq` at `sent_ns`, with `pad`
/// extra bytes.
pub fn message(signal: Signal, address: &str, stamp: Stamp, pad: usize) -> Message {
    let mut fields = vec![
        Value::Int(i64::from(stamp.publisher)),
        Value::Int(stamp.seq as i64),
        Value::Int(stamp.sent_ns as i64),
        Value::Int(i64::from(stamp.router)),
        Value::Int(i64::from(stamp.run)),
    ];
    if pad > 0 {
        fields.push(Value::Bytes(vec![0x5a; pad]));
    }
    let value = Value::Array(fields);
    match signal {
        Signal::Param => Message::Set(SetMessage {
            address: address.to_string(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        }),
        Signal::Event => Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: Some(SignalType::Event),
            value: None,
            payload: Some(value),
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        }),
    }
}

/// The stamp in a delivered SET or PUBLISH, if it carries one.
pub fn stamp_of(message: &Message) -> Option<Stamp> {
    let value = match message {
        Message::Set(set) => &set.value,
        Message::Publish(publish) => publish.payload.as_ref().or(publish.value.as_ref())?,
        _ => return None,
    };
    let Value::Array(fields) = value else {
        return None;
    };
    let int = |i: usize| fields.get(i).and_then(Value::as_i64);
    Some(Stamp {
        publisher: u32::try_from(int(0)?).ok()?,
        seq: u64::try_from(int(1)?).ok()?,
        sent_ns: u64::try_from(int(2)?).ok()?,
        router: u32::try_from(int(3)?).ok()?,
        run: u32::try_from(int(4)?).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::codec;

    #[test]
    fn a_stamp_survives_the_codec_for_both_signals() {
        let stamp = Stamp {
            publisher: 7,
            seq: 123_456,
            sent_ns: 9_876_543_210,
            router: 2,
            run: 0xdead_beef,
        };
        for signal in [Signal::Param, Signal::Event] {
            let frame = codec::encode(&message(signal, "/bench/a", stamp, 32)).unwrap();
            let (decoded, _) = codec::decode(&frame).unwrap();
            assert_eq!(stamp_of(&decoded), Some(stamp), "{signal:?}");
        }
    }

    #[test]
    fn other_values_carry_no_stamp() {
        let set = Message::Set(SetMessage {
            address: "/a".into(),
            value: Value::Float(1.0),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        });
        assert_eq!(stamp_of(&set), None);
    }
}
