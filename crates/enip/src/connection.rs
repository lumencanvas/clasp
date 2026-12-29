//! CIP connections for explicit messages: Forward Open and Forward Close.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cip::{self, service};
use crate::error::Error;

/// The vendor ID this end gives as the connection's originator.
const VENDOR: u16 = 0x4E50;
/// The requested packet interval: how often the controller expects a
/// message on the connection, in microseconds.
const RPI: u32 = 2_000_000;
/// The connection times out after 4 << this many RPIs without a message:
/// 64 of them, 128 seconds.
const MULTIPLIER: u8 = 4;
/// A connection idle this long is opened again before it is used, well
/// inside the controller's timeout.
pub(crate) const KEEP: Duration = Duration::from_secs(60);
/// Class 3, application triggered, the server end.
const TRANSPORT: u8 = 0xA3;
/// Point to point, low priority, of variable size: the bits above a
/// Forward Open's size.
const PARAMETERS: u16 = 0x4200;

/// The largest message on a connection Large Forward Open opens.
pub(crate) const LARGE: u16 = 4002;
/// The largest message on one Forward Open opens, and the largest
/// unconnected message.
pub(crate) const SMALL: u16 = 504;

/// What names a connection, chosen by this end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ids {
    /// The connection ID the controller sends on.
    pub t_o: u32,
    pub serial: u16,
    pub originator: u32,
}

impl Ids {
    /// Fresh numbers, so a connection left open by an earlier run is not
    /// mistaken for this one.
    pub fn new() -> Ids {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() ^ d.as_secs() as u32);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let mix = (nanos ^ n.wrapping_mul(0x9E37_79B9)).rotate_left(7);
        Ids {
            t_o: mix | 1,
            serial: (mix >> 8) as u16 ^ n as u16,
            originator: mix.wrapping_mul(0x85EB_CA6B) ^ std::process::id(),
        }
    }
}

/// A Forward Open (or Large Forward Open) for messages of up to `size`
/// bytes along `path`: the route, then the Message Router.
pub(crate) fn open(large: bool, size: u16, ids: &Ids, path: &[u8], timeout: Duration) -> Vec<u8> {
    let mut data = Vec::with_capacity(40 + path.len());
    data.extend_from_slice(&cip::ticks(timeout));
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&ids.t_o.to_le_bytes());
    data.extend_from_slice(&ids.serial.to_le_bytes());
    data.extend_from_slice(&VENDOR.to_le_bytes());
    data.extend_from_slice(&ids.originator.to_le_bytes());
    data.push(MULTIPLIER);
    data.extend_from_slice(&[0, 0, 0]);
    for _ in 0..2 {
        data.extend_from_slice(&RPI.to_le_bytes());
        if large {
            data.extend_from_slice(
                &((u32::from(PARAMETERS) << 16) | u32::from(size)).to_le_bytes(),
            );
        } else {
            data.extend_from_slice(&(PARAMETERS | (size & 0x01FF)).to_le_bytes());
        }
    }
    data.push(TRANSPORT);
    data.push((path.len() / 2) as u8);
    data.extend_from_slice(path);
    let code = if large {
        service::LARGE_FORWARD_OPEN
    } else {
        service::FORWARD_OPEN
    };
    cip::request(code, &cip::CONNECTION_MANAGER, &data)
}

/// The connection ID to send on, from a Forward Open's reply data.
pub(crate) fn opened(data: &[u8], ids: &Ids) -> Result<u32, Error> {
    let bytes = data
        .get(..8)
        .ok_or_else(|| Error::Protocol("a Forward Open reply cut short".into()))?;
    let o_t = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let t_o = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if t_o != ids.t_o {
        return Err(Error::Protocol(format!(
            "a Forward Open reply for connection 0x{t_o:08X}, not 0x{:08X}",
            ids.t_o
        )));
    }
    Ok(o_t)
}

/// A Forward Close of the connection `ids` name.
pub(crate) fn close(ids: &Ids, path: &[u8], timeout: Duration) -> Vec<u8> {
    let mut data = Vec::with_capacity(12 + path.len());
    data.extend_from_slice(&cip::ticks(timeout));
    data.extend_from_slice(&ids.serial.to_le_bytes());
    data.extend_from_slice(&VENDOR.to_le_bytes());
    data.extend_from_slice(&ids.originator.to_le_bytes());
    data.push((path.len() / 2) as u8);
    data.push(0);
    data.extend_from_slice(path);
    cip::request(service::FORWARD_CLOSE, &cip::CONNECTION_MANAGER, &data)
}

/// What a server reads of a Forward Open: the IDs, the largest message,
/// and the connection path.
#[cfg(feature = "server")]
pub(crate) struct Opening<'a> {
    pub ids: Ids,
    pub size: u16,
    pub path: &'a [u8],
}

#[cfg(feature = "server")]
pub(crate) fn opening(large: bool, data: &[u8]) -> Option<Opening<'_>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let params = if large { 4 } else { 2 };
    let path_at = 32 + 2 * params;
    let size = if large {
        u32_at(26)? as u16
    } else {
        u16_at(26)? & 0x01FF
    };
    let words = usize::from(*data.get(path_at - 1)?);
    Some(Opening {
        ids: Ids {
            t_o: u32_at(6)?,
            serial: u16_at(10)?,
            originator: u32_at(14)?,
        },
        size,
        path: data.get(path_at..path_at + 2 * words)?,
    })
}

/// The reply data of a Forward Open a server took.
#[cfg(feature = "server")]
pub(crate) fn accepted(o_t: u32, ids: &Ids) -> Vec<u8> {
    let mut out = Vec::with_capacity(26);
    out.extend_from_slice(&o_t.to_le_bytes());
    out.extend_from_slice(&ids.t_o.to_le_bytes());
    out.extend_from_slice(&ids.serial.to_le_bytes());
    out.extend_from_slice(&VENDOR.to_le_bytes());
    out.extend_from_slice(&ids.originator.to_le_bytes());
    out.extend_from_slice(&RPI.to_le_bytes());
    out.extend_from_slice(&RPI.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_differ() {
        let (a, b) = (Ids::new(), Ids::new());
        assert_ne!(a, b);
        assert_eq!(a.t_o & 1, 1);
    }

    #[test]
    fn a_reply_for_another_connection_is_refused() {
        let ids = Ids::new();
        let mut data = 7u32.to_le_bytes().to_vec();
        data.extend_from_slice(&ids.t_o.to_le_bytes());
        assert_eq!(opened(&data, &ids).unwrap(), 7);
        data[4] ^= 0xFF;
        assert!(opened(&data, &ids).is_err());
        assert!(opened(&data[..6], &ids).is_err());
    }

    #[test]
    fn parameters_carry_the_size() {
        let ids = Ids::new();
        let small = open(
            false,
            SMALL,
            &ids,
            &[0x20, 0x02, 0x24, 0x01],
            Duration::from_secs(5),
        );
        let data = &small[6..];
        assert_eq!(&data[26..28], &0x43F8u16.to_le_bytes());
        let large = open(true, LARGE, &ids, &[], Duration::from_secs(5));
        assert_eq!(large[0], service::LARGE_FORWARD_OPEN);
        assert_eq!(&large[6 + 26..6 + 30], &0x4200_0FA2u32.to_le_bytes());
    }
}
