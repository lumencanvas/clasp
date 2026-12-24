//! Decoding received messages, without copying.

use crate::msg;
use crate::wire::{Reader, ValueRef};

/// Decoded message (zero-copy where possible)
#[derive(Debug)]
pub enum Message<'a> {
    Hello {
        name: &'a str,
        version: u8,
    },
    Welcome {
        session: &'a str,
    },
    Announce {
        signal_count: u16,
    },
    Set {
        address: &'a str,
        value: ValueRef<'a>,
    },
    /// Current values: sent after WELCOME and in answer to a subscription.
    Snapshot {
        params: Snapshot<'a>,
    },
    Subscribe {
        id: u32,
        pattern: &'a str,
    },
    Unsubscribe {
        id: u32,
    },
    Publish {
        address: &'a str,
    },
    Bundle {
        message_count: u16,
    },
    Sync {
        timestamp: u64,
    },
    Ping,
    Pong,
    Query {
        pattern: &'a str,
    },
    Result {
        signal_count: u16,
    },
    Error {
        code: u16,
        message: &'a str,
    },
    Unknown(u8),
}

/// One param of a [`Snapshot`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapshotParam<'a> {
    pub address: &'a str,
    pub value: ValueRef<'a>,
    pub revision: u64,
}

/// The params of a SNAPSHOT, read from the frame as they are iterated. It
/// ends early at an entry that is cut short or cannot be read.
#[derive(Clone, Debug)]
pub struct Snapshot<'a> {
    left: u16,
    data: Reader<'a>,
}

impl<'a> Iterator for Snapshot<'a> {
    type Item = SnapshotParam<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        let param = read_param(&mut self.data);
        if param.is_none() {
            self.left = 0;
        }
        param
    }
}

/// Format: address + vtype(1) + value_data + revision(8) + opt_flags(1) +
/// [writer] + [timestamp(8)]
fn read_param<'a>(r: &mut Reader<'a>) -> Option<SnapshotParam<'a>> {
    let address = r.str()?;
    let vtype = r.u8()?;
    let value = r.value(vtype)?;
    let revision = r.u64()?;
    let flags = r.u8()?;
    if flags & 0x01 != 0 {
        r.bytes()?;
    }
    if flags & 0x02 != 0 {
        r.u64()?;
    }
    Some(SnapshotParam {
        address,
        value,
        revision,
    })
}

/// Decode a message from a frame payload. `None` if it is cut short.
pub fn decode_message(payload: &[u8]) -> Option<Message<'_>> {
    let mut r = Reader::new(payload);
    let msg_type = r.u8()?;

    Some(match msg_type {
        msg::HELLO => {
            // version(1) + features(1) + name + token
            let version = r.u8()?;
            r.u8()?;
            let name = r.str()?;
            Message::Hello { name, version }
        }
        msg::WELCOME => {
            // version(1) + features(1) + time(8) + session + name + token
            r.take(10)?;
            Message::Welcome { session: r.str()? }
        }
        msg::SET => {
            // flags(1) + address + value_data + [revision] + [ttl]
            // Flags: [has_rev:1][lock:1][unlock:1][has_ttl:1][vtype:4]
            let flags = r.u8()?;
            let address = r.str()?;
            let value = r.value(flags & 0x0F)?;
            Message::Set { address, value }
        }
        msg::SNAPSHOT => Message::Snapshot {
            params: Snapshot {
                left: r.u16()?,
                data: r,
            },
        },
        msg::SUBSCRIBE => Message::Subscribe {
            id: r.u32()?,
            pattern: r.str()?,
        },
        msg::UNSUBSCRIBE => Message::Unsubscribe { id: r.u32()? },
        msg::PING => Message::Ping,
        msg::PONG => Message::Pong,
        msg::ERROR => Message::Error {
            code: r.u16()?,
            message: r.str().unwrap_or(""),
        },
        msg::ANNOUNCE => {
            // namespace + signal_count(2) + signals...
            r.bytes()?;
            Message::Announce {
                signal_count: r.u16()?,
            }
        }
        msg::PUBLISH => {
            // flags(1) + address + payload
            r.u8()?;
            Message::Publish { address: r.str()? }
        }
        msg::BUNDLE => {
            // flags(1) + message_count(2) + [timestamp] + messages...
            r.u8()?;
            Message::Bundle {
                message_count: r.u16()?,
            }
        }
        msg::SYNC => {
            // flags(1) + t1(8) + [t2] + [t3]
            r.u8()?;
            Message::Sync {
                timestamp: r.u64()?,
            }
        }
        msg::QUERY => Message::Query { pattern: r.str()? },
        msg::RESULT => Message::Result {
            signal_count: r.u16()?,
        },
        _ => Message::Unknown(msg_type),
    })
}
