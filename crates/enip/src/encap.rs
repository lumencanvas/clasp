//! EtherNet/IP encapsulation: the 24-byte header every message has, and
//! the common packet format items inside it.

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};

/// Bytes of an encapsulation header.
pub(crate) const HEADER: usize = 24;

pub(crate) mod command {
    pub const REGISTER_SESSION: u16 = 0x0065;
    pub const UNREGISTER_SESSION: u16 = 0x0066;
    pub const SEND_RR_DATA: u16 = 0x006F;
    pub const SEND_UNIT_DATA: u16 = 0x0070;
}

pub(crate) mod item {
    pub const NULL_ADDRESS: u16 = 0x0000;
    pub const CONNECTED_ADDRESS: u16 = 0x00A1;
    pub const CONNECTED_DATA: u16 = 0x00B1;
    pub const UNCONNECTED_DATA: u16 = 0x00B2;
}

/// An encapsulation header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Header {
    pub command: u16,
    pub length: u16,
    pub session: u32,
    pub status: u32,
    pub context: u64,
}

/// A whole message: the header, then `data`.
pub(crate) fn frame(command: u16, session: u32, status: u32, context: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + data.len());
    out.extend_from_slice(&command.to_le_bytes());
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(&session.to_le_bytes());
    out.extend_from_slice(&status.to_le_bytes());
    out.extend_from_slice(&context.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn header(bytes: &[u8; HEADER]) -> Header {
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let mut context = [0; 8];
    context.copy_from_slice(&bytes[12..20]);
    Header {
        command: u16_at(0),
        length: u16_at(2),
        session: u32_at(4),
        status: u32_at(8),
        context: u64::from_le_bytes(context),
    }
}

/// Read one message. `Ok(None)` when the stream ends before a header
/// starts.
pub(crate) async fn read<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> io::Result<Option<(Header, Vec<u8>)>> {
    let mut head = [0; HEADER];
    match stream.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let header = header(&head);
    let mut data = vec![0; usize::from(header.length)];
    stream.read_exact(&mut data).await?;
    Ok(Some((header, data)))
}

/// The data of SendRRData or SendUnitData: an interface handle of 0, a
/// timeout, then the items.
pub(crate) fn packet(timeout: u16, items: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&timeout.to_le_bytes());
    out.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for (kind, data) in items {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// The items of SendRRData or SendUnitData data.
pub(crate) fn items(data: &[u8]) -> Result<Vec<(u16, &[u8])>, String> {
    let rest = data
        .get(6..)
        .ok_or("a packet shorter than its interface handle and timeout")?;
    let count = rest
        .get(..2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or("a packet with no item count")?;
    let mut at = 2;
    let mut out = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let head = rest.get(at..at + 4).ok_or("a packet item cut short")?;
        let kind = u16::from_le_bytes([head[0], head[1]]);
        let len = usize::from(u16::from_le_bytes([head[2], head[3]]));
        let body = rest
            .get(at + 4..at + 4 + len)
            .ok_or("a packet item cut short")?;
        out.push((kind, body));
        at += 4 + len;
    }
    Ok(out)
}

/// The first item of `kind`.
pub(crate) fn find<'a>(items: &[(u16, &'a [u8])], kind: u16) -> Option<&'a [u8]> {
    items
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, data)| *data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_frame_reads_back() {
        let data = packet(
            0,
            &[
                (item::NULL_ADDRESS, &[]),
                (item::UNCONNECTED_DATA, &[1, 2, 3]),
            ],
        );
        let bytes = frame(command::SEND_RR_DATA, 0x1234, 0, 99, &data);
        let (head, body) = read(&mut bytes.as_slice()).await.unwrap().unwrap();
        assert_eq!(head.command, command::SEND_RR_DATA);
        assert_eq!(head.session, 0x1234);
        assert_eq!(head.context, 99);
        assert_eq!(usize::from(head.length), body.len());
        let found = items(&body).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(find(&found, item::UNCONNECTED_DATA), Some(&[1u8, 2, 3][..]));
        assert_eq!(find(&found, item::CONNECTED_DATA), None);
    }

    #[tokio::test]
    async fn short_input() {
        assert!(read(&mut &[][..]).await.unwrap().is_none());
        assert!(read(&mut &[0u8; 10][..]).await.unwrap().is_none());
        let mut cut = frame(command::SEND_RR_DATA, 1, 0, 0, &[0; 8]);
        cut.truncate(HEADER + 4);
        assert!(read(&mut cut.as_slice()).await.is_err());
        assert!(items(&[0; 4]).is_err());
        assert!(items(&[0, 0, 0, 0, 0, 0, 1, 0, 0xB2, 0, 9, 0]).is_err());
    }
}
