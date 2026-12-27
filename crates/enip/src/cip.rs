//! CIP messages: requests to an object, their replies, Unconnected Send
//! and Multiple Service Packet.

use std::time::Duration;

use crate::error::{Error, Status};

/// The Connection Manager, class 6 instance 1.
pub(crate) const CONNECTION_MANAGER: [u8; 4] = [0x20, 0x06, 0x24, 0x01];
/// The Message Router, class 2 instance 1.
pub(crate) const MESSAGE_ROUTER: [u8; 4] = [0x20, 0x02, 0x24, 0x01];
/// The Identity object, class 1 instance 1.
pub(crate) const IDENTITY: [u8; 4] = [0x20, 0x01, 0x24, 0x01];
/// The Symbol class, which lists a controller's tags.
pub(crate) const SYMBOL_CLASS: u8 = 0x6B;
/// The Template class, which describes structures.
pub(crate) const TEMPLATE_CLASS: u8 = 0x6C;

/// Service codes. A code means different services on different objects,
/// so several share a number.
pub mod service {
    pub const GET_ATTRIBUTES_ALL: u8 = 0x01;
    pub const GET_ATTRIBUTE_LIST: u8 = 0x03;
    pub const MULTIPLE_SERVICE_PACKET: u8 = 0x0A;
    /// Read Tag on a tag; Read Template on a template.
    pub const READ_TAG: u8 = 0x4C;
    pub const WRITE_TAG: u8 = 0x4D;
    /// Read Modify Write Tag on a tag; Forward Close on the Connection
    /// Manager.
    pub const READ_MODIFY_WRITE: u8 = 0x4E;
    pub const FORWARD_CLOSE: u8 = 0x4E;
    /// Read Tag Fragmented on a tag; Unconnected Send on the Connection
    /// Manager.
    pub const READ_FRAGMENTED: u8 = 0x52;
    pub const UNCONNECTED_SEND: u8 = 0x52;
    pub const WRITE_FRAGMENTED: u8 = 0x53;
    pub const FORWARD_OPEN: u8 = 0x54;
    pub const GET_INSTANCE_ATTRIBUTE_LIST: u8 = 0x55;
    pub const LARGE_FORWARD_OPEN: u8 = 0x5B;
    /// Set in a reply's service code.
    pub const REPLY: u8 = 0x80;
}

/// A request: the service, the path (an even number of bytes) and its
/// data.
pub(crate) fn request(service: u8, path: &[u8], data: &[u8]) -> Vec<u8> {
    debug_assert!(path.len() % 2 == 0, "a CIP path is whole words");
    let mut out = Vec::with_capacity(2 + path.len() + data.len());
    out.push(service);
    out.push((path.len() / 2) as u8);
    out.extend_from_slice(path);
    out.extend_from_slice(data);
    out
}

/// A reply, borrowed from the bytes it came in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reply<'a> {
    pub service: u8,
    pub status: Status,
    pub data: &'a [u8],
}

impl<'a> Reply<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Reply<'a>, Error> {
        if bytes.len() < 4 {
            return Err(Error::Protocol(format!(
                "a CIP reply of {} bytes",
                bytes.len()
            )));
        }
        if bytes[0] & service::REPLY == 0 {
            return Err(Error::Protocol(format!(
                "service 0x{:02X} where a reply was due",
                bytes[0]
            )));
        }
        let words = usize::from(bytes[3]);
        let end = 4 + words * 2;
        let ext = bytes
            .get(4..end)
            .ok_or_else(|| Error::Protocol("a CIP reply cut short in its status".into()))?;
        Ok(Reply {
            service: bytes[0] & !service::REPLY,
            status: Status {
                general: bytes[2],
                extended: ext
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|w| u16::from_le_bytes(*w))
                    .collect(),
            },
            data: &bytes[end..],
        })
    }

    /// The reply, checked to answer `service`.
    pub fn to(bytes: &'a [u8], service: u8) -> Result<Reply<'a>, Error> {
        let reply = Reply::parse(bytes)?;
        if reply.service == service::UNCONNECTED_SEND
            && service != service::UNCONNECTED_SEND
            && !reply.status.is_ok()
        {
            // The Connection Manager could not send it on: the route
            // failed. (Read Tag Fragmented shares the code, so its own
            // replies are read as they are.)
            return Err(Error::Rejected(reply.status));
        }
        if reply.service != service {
            return Err(Error::Protocol(format!(
                "a reply to service 0x{:02X} where one to 0x{service:02X} was due",
                reply.service
            )));
        }
        Ok(reply)
    }

    /// The data, when the status is success.
    pub fn ok(self) -> Result<&'a [u8], Error> {
        if self.status.is_ok() {
            Ok(self.data)
        } else {
            Err(Error::Rejected(self.status))
        }
    }
}

/// A reply, made by a server.
#[cfg(feature = "server")]
pub(crate) fn reply(service: u8, status: &Status, data: &[u8]) -> Vec<u8> {
    let mut out = vec![
        service | service::REPLY,
        0,
        status.general,
        status.extended.len() as u8,
    ];
    for word in &status.extended {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(data);
    out
}

/// The priority and time tick byte, and the number of ticks, nearest
/// `timeout` (a tick of 2^n milliseconds, up to 255 of them).
pub(crate) fn ticks(timeout: Duration) -> [u8; 2] {
    let ms = timeout.as_millis().clamp(1, 255 << 15) as u64;
    let mut n = 0;
    while ms >> n > 255 {
        n += 1;
    }
    [n as u8, (ms >> n).max(1) as u8]
}

/// `message`, sent on through `route` by the Connection Manager.
pub(crate) fn unconnected_send(message: &[u8], route: &[u8], timeout: Duration) -> Vec<u8> {
    let mut data = Vec::with_capacity(8 + message.len() + route.len());
    data.extend_from_slice(&ticks(timeout));
    data.extend_from_slice(&(message.len() as u16).to_le_bytes());
    data.extend_from_slice(message);
    if message.len() % 2 == 1 {
        data.push(0);
    }
    data.push((route.len() / 2) as u8);
    data.push(0);
    data.extend_from_slice(route);
    request(service::UNCONNECTED_SEND, &CONNECTION_MANAGER, &data)
}

/// Bytes a Multiple Service Packet adds to its requests, or to their
/// replies: the reply header, the count, and an offset each.
pub(crate) const MULTIPLE_OVERHEAD: usize = 2 + MESSAGE_ROUTER.len() + 2;
pub(crate) const OFFSET: usize = 2;

/// Several requests as one, to the Message Router.
pub(crate) fn multiple(requests: &[Vec<u8>]) -> Vec<u8> {
    request(
        service::MULTIPLE_SERVICE_PACKET,
        &MESSAGE_ROUTER,
        &pack(requests),
    )
}

/// A count, an offset each from the count, then each message: the data
/// of a Multiple Service Packet request and of its reply.
pub(crate) fn pack(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&(messages.len() as u16).to_le_bytes());
    let mut offset = 2 + 2 * messages.len();
    for message in messages {
        data.extend_from_slice(&(offset as u16).to_le_bytes());
        offset += message.len();
    }
    for message in messages {
        data.extend_from_slice(message);
    }
    data
}

/// The messages in the data of a Multiple Service Packet.
pub(crate) fn unpack(data: &[u8]) -> Result<Vec<&[u8]>, Error> {
    let bad = |why: &str| Error::Protocol(format!("a Multiple Service Packet {why}"));
    let count = data
        .get(..2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
        .ok_or_else(|| bad("with no count"))?;
    let offsets = data
        .get(2..2 + 2 * count)
        .ok_or_else(|| bad("cut short in its offsets"))?;
    let offsets: Vec<usize> = offsets
        .as_chunks::<2>()
        .0
        .iter()
        .map(|w| usize::from(u16::from_le_bytes(*w)))
        .collect();
    let mut out = Vec::with_capacity(count);
    for (i, &start) in offsets.iter().enumerate() {
        let end = offsets.get(i + 1).copied().unwrap_or(data.len());
        if start < 2 + 2 * count || start > end || end > data.len() {
            return Err(bad("with an offset out of place"));
        }
        out.push(&data[start..end]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_and_its_status() {
        let bytes = [0xCC, 0, 0xFF, 1, 0x07, 0x21, 9];
        let reply = Reply::to(&bytes, service::READ_TAG).unwrap();
        assert_eq!(reply.status, Status::with(0xFF, Status::TYPE_MISMATCH));
        assert_eq!(reply.data, &[9]);
        let err = Reply::to(&bytes, service::READ_TAG)
            .unwrap()
            .ok()
            .unwrap_err();
        assert!(err.to_string().contains("type is not the tag's"));
        assert!(Reply::to(&bytes, service::WRITE_TAG).is_err());
        assert!(Reply::parse(&[0x4C, 0, 0, 0]).is_err());
        assert!(Reply::parse(&[0xCC, 0, 0, 2, 0]).is_err());
    }

    #[test]
    fn unconnected_send_pads_and_routes() {
        let message = request(service::READ_TAG, &[0x91, 1, b'A', 0], &[1, 0]);
        assert_eq!(message.len(), 8);
        let odd = [1, 2, 3];
        let sent = unconnected_send(&odd, &[1, 0], Duration::from_secs(5));
        assert_eq!(&sent[..6], &[0x52, 2, 0x20, 0x06, 0x24, 0x01]);
        let data = &sent[6..];
        assert_eq!(&data[2..4], &3u16.to_le_bytes());
        assert_eq!(&data[4..8], &[1, 2, 3, 0]);
        assert_eq!(&data[8..], &[1, 0, 1, 0]);
    }

    #[test]
    fn ticks_come_near_the_timeout() {
        let [n, count] = ticks(Duration::from_secs(5));
        assert_eq!(u64::from(count) << n, 4992);
        assert_eq!(ticks(Duration::from_millis(100)), [0, 100]);
        assert_eq!(ticks(Duration::ZERO), [0, 1]);
    }

    #[test]
    fn packed_messages_unpack() {
        let messages = vec![vec![1, 2], vec![], vec![3, 4, 5]];
        let data = pack(&messages);
        let back = unpack(&data).unwrap();
        assert_eq!(back, vec![&[1u8, 2][..], &[][..], &[3u8, 4, 5][..]]);
        assert!(unpack(&[2, 0, 6, 0]).is_err());
        assert!(unpack(&[1, 0, 9, 0, 0]).is_err());
        assert!(unpack(&[1, 0, 0, 0]).is_err());
    }
}
