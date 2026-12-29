//! S7comm messages (PDUs): a header, then parameters and data. A job goes
//! to the PLC; an ack with data comes back, carrying an error class and
//! code when the PLC refuses the whole job, and a return code for each
//! item it read or wrote.

use crate::area::Area;
use crate::error::{Error, HeaderError, ItemError};

pub(crate) const JOB: u8 = 0x01;
pub(crate) const ACK_DATA: u8 = 0x03;

pub(crate) const SETUP: u8 = 0xF0;
pub(crate) const READ: u8 = 0x04;
pub(crate) const WRITE: u8 = 0x05;

/// An item's return code when it went through.
pub(crate) const SUCCESS: u8 = 0xFF;

/// The transport sizes of an item's address.
pub(crate) const BIT: u8 = 0x01;
pub(crate) const BYTE: u8 = 0x02;
pub(crate) const COUNTER: u8 = 0x1C;
pub(crate) const TIMER: u8 = 0x1D;

/// The transport sizes of an item's data.
pub(crate) const DATA_BIT: u8 = 0x03;
pub(crate) const DATA_BYTES: u8 = 0x04;
pub(crate) const DATA_OCTETS: u8 = 0x09;

/// A header and the parameters and data after it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pdu<'a> {
    pub rosctr: u8,
    pub pdu_ref: u16,
    /// Set in an ack when the PLC refused the job.
    pub error: Option<HeaderError>,
    pub params: &'a [u8],
    pub data: &'a [u8],
}

fn protocol(why: impl Into<String>) -> Error {
    Error::Protocol(why.into())
}

/// A job: function parameters and data, numbered `pdu_ref`.
pub(crate) fn job(pdu_ref: u16, params: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x32, JOB, 0, 0];
    out.extend_from_slice(&pdu_ref.to_be_bytes());
    out.extend_from_slice(&(params.len() as u16).to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(params);
    out.extend_from_slice(data);
    out
}

/// The answer to job `pdu_ref`.
#[cfg(feature = "server")]
pub(crate) fn ack_data(pdu_ref: u16, error: (u8, u8), params: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x32, ACK_DATA, 0, 0];
    out.extend_from_slice(&pdu_ref.to_be_bytes());
    out.extend_from_slice(&(params.len() as u16).to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(&[error.0, error.1]);
    out.extend_from_slice(params);
    out.extend_from_slice(data);
    out
}

/// The message in `bytes`.
pub(crate) fn parse(bytes: &[u8]) -> Result<Pdu<'_>, Error> {
    if bytes.len() < 10 || bytes[0] != 0x32 {
        return Err(protocol("no S7comm header"));
    }
    let rosctr = bytes[1];
    let pdu_ref = u16::from_be_bytes([bytes[4], bytes[5]]);
    let params = usize::from(u16::from_be_bytes([bytes[6], bytes[7]]));
    let data = usize::from(u16::from_be_bytes([bytes[8], bytes[9]]));
    let (head, error) = match rosctr {
        0x02 | ACK_DATA => {
            if bytes.len() < 12 {
                return Err(protocol("a short ack"));
            }
            let (class, code) = (bytes[10], bytes[11]);
            let error = (class != 0 || code != 0).then_some(HeaderError { class, code });
            (12, error)
        }
        _ => (10, None),
    };
    if bytes.len() < head + params + data {
        return Err(protocol("a message shorter than its header says"));
    }
    Ok(Pdu {
        rosctr,
        pdu_ref,
        error,
        params: &bytes[head..head + params],
        data: &bytes[head + params..head + params + data],
    })
}

/// The parameters of a setup asking for a PDU of `size` bytes and one job
/// at a time.
pub(crate) fn setup(size: u16) -> Vec<u8> {
    let mut out = vec![SETUP, 0, 0, 1, 0, 1];
    out.extend_from_slice(&size.to_be_bytes());
    out
}

/// The PDU size in a setup's parameters.
pub(crate) fn setup_size(params: &[u8]) -> Result<u16, Error> {
    match params {
        [SETUP, _, _, _, _, _, hi, lo, ..] => Ok(u16::from_be_bytes([*hi, *lo])),
        _ => Err(protocol("no PDU size in the setup's answer")),
    }
}

/// One item's address: where, and how much.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spec {
    pub area: Area,
    /// The byte offset, or the number of a timer or counter.
    pub start: u32,
    pub bit: u8,
    pub transport: u8,
    /// In units of `transport`: bytes, bits, timers or counters.
    pub count: u16,
}

impl Spec {
    /// `count` bytes (or timers, or counters) of `area` from `start`.
    pub fn bytes(area: Area, start: u32, count: u16) -> Spec {
        let transport = match area {
            Area::Timers => TIMER,
            Area::Counters => COUNTER,
            _ => BYTE,
        };
        Spec {
            area,
            start,
            bit: 0,
            transport,
            count,
        }
    }

    pub fn bit(area: Area, byte: u32, bit: u8) -> Spec {
        Spec {
            area,
            start: byte,
            bit,
            transport: BIT,
            count: 1,
        }
    }

    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&[0x12, 0x0A, 0x10, self.transport]);
        out.extend_from_slice(&self.count.to_be_bytes());
        out.extend_from_slice(&self.area.db().to_be_bytes());
        out.push(self.area.code());
        let address = match self.area {
            Area::Timers | Area::Counters => self.start,
            _ => self.start << 3 | u32::from(self.bit),
        };
        out.extend_from_slice(&address.to_be_bytes()[1..]);
    }

    #[cfg(feature = "server")]
    pub fn take(bytes: &[u8]) -> Option<Spec> {
        let [0x12, 0x0A, 0x10, transport, c1, c2, d1, d2, area, a1, a2, a3] = *bytes.get(..12)?
        else {
            return None;
        };
        let area = Area::from_code(area, u16::from_be_bytes([d1, d2]))?;
        let address = u32::from_be_bytes([0, a1, a2, a3]);
        let (start, bit) = match area {
            Area::Timers | Area::Counters => (address, 0),
            _ => (address >> 3, (address & 7) as u8),
        };
        Some(Spec {
            area,
            start,
            bit,
            transport,
            count: u16::from_be_bytes([c1, c2]),
        })
    }
}

/// The parameters of a read or write of `specs`.
pub(crate) fn items(function: u8, specs: &[Spec]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + 12 * specs.len());
    out.extend_from_slice(&[function, specs.len() as u8]);
    for spec in specs {
        spec.put(&mut out);
    }
    out
}

/// The specs of a read or write's parameters.
#[cfg(feature = "server")]
pub(crate) fn take_items(params: &[u8]) -> Option<Vec<Spec>> {
    let count = usize::from(*params.get(1)?);
    (0..count)
        .map(|i| Spec::take(params.get(2 + 12 * i..)?))
        .collect()
}

/// One item of data: its return code, then its transport size and length,
/// then the bytes, and a fill byte after an odd length unless it is last.
pub(crate) fn put_data(out: &mut Vec<u8>, code: u8, transport: u8, bytes: &[u8], last: bool) {
    let length = match transport {
        DATA_BIT => 1,
        DATA_BYTES => bytes.len() * 8,
        _ => bytes.len(),
    };
    out.extend_from_slice(&[code, transport]);
    out.extend_from_slice(&(length as u16).to_be_bytes());
    out.extend_from_slice(bytes);
    if bytes.len() % 2 == 1 && !last {
        out.push(0);
    }
}

/// The data of `count` items, as a read's answer or a write's job carries
/// them: for each, its first byte (a return code, or 0 in a write) and its
/// bytes.
pub(crate) fn take_data(data: &[u8], count: usize) -> Result<Vec<(u8, Vec<u8>)>, Error> {
    let mut out = Vec::with_capacity(count);
    let mut at = 0;
    for i in 0..count {
        let Some([code, transport, l1, l2]) =
            data.get(at..at + 4).map(|h| [h[0], h[1], h[2], h[3]])
        else {
            return Err(protocol(format!("item {} of {count} is missing", i + 1)));
        };
        let length = usize::from(u16::from_be_bytes([l1, l2]));
        let bytes = match transport {
            DATA_BIT | DATA_BYTES | 0x05 => length.div_ceil(8),
            _ => length,
        };
        let Some(value) = data.get(at + 4..at + 4 + bytes) else {
            return Err(protocol(format!("item {} of {count} is cut short", i + 1)));
        };
        out.push((code, value.to_vec()));
        at += 4 + bytes + (bytes % 2);
    }
    Ok(out)
}

/// The items of a read's answer: each one's bytes, or why it was refused.
pub(crate) fn read_answer(
    data: &[u8],
    count: usize,
) -> Result<Vec<Result<Vec<u8>, ItemError>>, Error> {
    Ok(take_data(data, count)?
        .into_iter()
        .map(|(code, bytes)| match code {
            SUCCESS => Ok(bytes),
            code => Err(ItemError { code }),
        })
        .collect())
}

/// The items of a write's answer: a return code each.
pub(crate) fn write_answer(data: &[u8], count: usize) -> Result<Vec<Result<(), ItemError>>, Error> {
    let codes = data
        .get(..count)
        .ok_or_else(|| protocol(format!("{} return codes for {count} items", data.len())))?;
    Ok(codes
        .iter()
        .map(|code| match *code {
            SUCCESS => Ok(()),
            code => Err(ItemError { code }),
        })
        .collect())
}

#[cfg(test)]
#[path = "pdu_tests.rs"]
mod tests;
