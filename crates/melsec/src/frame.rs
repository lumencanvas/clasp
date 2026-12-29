//! 3E and 4E frames, in binary and in ASCII.
//!
//! A request is a subheader (`50 00`, or `54 00` with a serial number for
//! 4E), the route (network, station, module I/O, multidrop station), the
//! length of what follows, the monitoring timer, the command and
//! subcommand, and the command's data. An answer has `D0 00` or `D4 00`,
//! the route, the length, an end code (0 when it went through) and data.
//! Binary numbers are little endian; ASCII writes each as hex characters,
//! most significant first.

use crate::device::{Device, Notation, Series};
use crate::error::Error;

/// Batch read.
pub(crate) const READ: u16 = 0x0401;
/// Batch write.
pub(crate) const WRITE: u16 = 0x1401;
/// Read the CPU's model name.
pub(crate) const TYPE_NAME: u16 = 0x0101;

/// The frame: 3E, or 4E, which adds a serial number to match an answer to
/// its request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Frame {
    #[default]
    E3,
    E4,
}

/// The communication data code, set in the PLC's Ethernet settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Code {
    #[default]
    Binary,
    Ascii,
}

/// Which station a request is for, through the module it arrives at. The
/// default is the CPU the Ethernet port belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub network: u8,
    pub station: u8,
    pub module_io: u16,
    pub multidrop: u8,
}

impl Default for Target {
    fn default() -> Target {
        Target {
            network: 0,
            station: 0xFF,
            module_io: 0x03FF,
            multidrop: 0,
        }
    }
}

/// The subcommand for device access: bits or words, Q or iQ-R form.
pub(crate) fn subcommand(bits: bool, extended: bool) -> u16 {
    u16::from(bits) | if extended { 2 } else { 0 }
}

/// Writes numbers as the code has them.
pub(crate) struct Writer {
    code: Code,
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn byte(&mut self, v: u8) {
        match self.code {
            Code::Binary => self.buf.push(v),
            Code::Ascii => self.buf.extend(format!("{v:02X}").bytes()),
        }
    }

    pub fn word(&mut self, v: u16) {
        match self.code {
            Code::Binary => self.buf.extend(v.to_le_bytes()),
            Code::Ascii => self.buf.extend(format!("{v:04X}").bytes()),
        }
    }

    /// A device and its number: in binary the number then the code, in
    /// ASCII the code then the number in the device's own notation.
    pub fn device(&mut self, device: Device, number: u32, series: Series) {
        let extended = series.extended();
        match self.code {
            Code::Binary if extended => {
                self.buf.extend(number.to_le_bytes());
                self.buf.extend(device.code().to_le_bytes());
            }
            Code::Binary => {
                self.buf.extend(&number.to_le_bytes()[..3]);
                self.buf.push(device.code() as u8);
            }
            Code::Ascii => {
                self.buf.extend(device.ascii_code(extended).bytes());
                let width = if extended { 8 } else { 6 };
                let digits = match device.notation(series) {
                    Notation::Decimal => format!("{number:0width$}"),
                    Notation::Hex => format!("{number:0width$X}"),
                    Notation::Octal => format!("{number:0width$o}"),
                };
                self.buf.extend(digits.bytes());
            }
        }
    }

    /// Bits: two to a byte in binary, the first in the high nibble; one
    /// character each in ASCII.
    pub fn bits(&mut self, bits: &[bool]) {
        match self.code {
            Code::Binary => {
                for pair in bits.chunks(2) {
                    let hi = u8::from(pair[0]) << 4;
                    let lo = pair.get(1).map_or(0, |b| u8::from(*b));
                    self.buf.push(hi | lo);
                }
            }
            Code::Ascii => self
                .buf
                .extend(bits.iter().map(|b| if *b { b'1' } else { b'0' })),
        }
    }

    pub fn words(&mut self, words: &[u16]) {
        for w in words {
            self.word(*w);
        }
    }
}

/// Reads numbers as the code has them.
pub(crate) struct Reader<'a> {
    code: Code,
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(code: Code, buf: &'a [u8]) -> Reader<'a> {
        Reader { code, buf, pos: 0 }
    }

    #[cfg(any(test, feature = "server"))]
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let out = self
            .buf
            .get(self.pos..self.pos + n)
            .ok_or_else(|| Error::Protocol("it is cut short".into()))?;
        self.pos += n;
        Ok(out)
    }

    fn hex(&mut self, chars: usize) -> Result<u32, Error> {
        let text = self.take(chars)?;
        std::str::from_utf8(text)
            .ok()
            .and_then(|t| u32::from_str_radix(t, 16).ok())
            .ok_or_else(|| {
                Error::Protocol(format!("{:?} is not hex", String::from_utf8_lossy(text)))
            })
    }

    pub fn byte(&mut self) -> Result<u8, Error> {
        match self.code {
            Code::Binary => Ok(self.take(1)?[0]),
            Code::Ascii => Ok(self.hex(2)? as u8),
        }
    }

    pub fn word(&mut self) -> Result<u16, Error> {
        match self.code {
            Code::Binary => {
                let b = self.take(2)?;
                Ok(u16::from_le_bytes([b[0], b[1]]))
            }
            Code::Ascii => Ok(self.hex(4)? as u16),
        }
    }

    #[cfg(any(test, feature = "server"))]
    pub fn device(&mut self, series: Series) -> Result<(Device, u32), Error> {
        let extended = series.extended();
        let unknown = |what: String| Error::Protocol(format!("{what} is not a device"));
        match self.code {
            Code::Binary => {
                let (number, code) = if extended {
                    let b = self.take(6)?;
                    (
                        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                        u16::from_le_bytes([b[4], b[5]]),
                    )
                } else {
                    let b = self.take(4)?;
                    (u32::from_le_bytes([b[0], b[1], b[2], 0]), u16::from(b[3]))
                };
                let device =
                    Device::from_code(code).ok_or_else(|| unknown(format!("0x{code:02X}")))?;
                Ok((device, number))
            }
            Code::Ascii => {
                let name = self.take(if extended { 4 } else { 2 })?;
                let name = String::from_utf8_lossy(name).into_owned();
                let device = Device::from_ascii(&name).ok_or_else(|| unknown(name))?;
                let digits = self.take(if extended { 8 } else { 6 })?;
                let number = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|t| u32::from_str_radix(t, device.notation(series).radix()).ok())
                    .ok_or_else(|| Error::Protocol("a device number does not parse".into()))?;
                Ok((device, number))
            }
        }
    }

    pub fn bits(&mut self, n: usize) -> Result<Vec<bool>, Error> {
        match self.code {
            Code::Binary => {
                let bytes = self.take(n.div_ceil(2))?;
                Ok((0..n)
                    .map(|i| {
                        let b = bytes[i / 2];
                        (if i % 2 == 0 { b >> 4 } else { b }) & 1 == 1
                    })
                    .collect())
            }
            Code::Ascii => self
                .take(n)?
                .iter()
                .map(|c| match c {
                    b'0' => Ok(false),
                    b'1' => Ok(true),
                    _ => Err(Error::Protocol("a bit is not 0 or 1".into())),
                })
                .collect(),
        }
    }

    pub fn words(&mut self, n: usize) -> Result<Vec<u16>, Error> {
        (0..n).map(|_| self.word()).collect()
    }

    pub fn rest(&mut self) -> &'a [u8] {
        let out = &self.buf[self.pos..];
        self.pos = self.buf.len();
        out
    }
}

/// The start of a frame: who it is for, and for 4E its serial number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub frame: Frame,
    pub serial: u16,
    pub target: Target,
}

/// How many bytes a frame has up to and with its length field.
pub(crate) fn head_len(code: Code, frame: Frame) -> usize {
    match (code, frame) {
        (Code::Binary, Frame::E3) => 9,
        (Code::Binary, Frame::E4) => 13,
        (Code::Ascii, Frame::E3) => 18,
        (Code::Ascii, Frame::E4) => 26,
    }
}

/// The subheader of a request (`answer` false) or an answer.
fn subheader(frame: Frame, answer: bool) -> u8 {
    match (frame, answer) {
        (Frame::E3, false) => 0x50,
        (Frame::E4, false) => 0x54,
        (Frame::E3, true) => 0xD0,
        (Frame::E4, true) => 0xD4,
    }
}

/// A whole frame: its head, then what `body` writes after the length.
pub(crate) fn build(
    code: Code,
    head: Head,
    answer: bool,
    body: impl FnOnce(&mut Writer),
) -> Vec<u8> {
    let mut w = Writer {
        code,
        buf: Vec::with_capacity(64),
    };
    let sub = subheader(head.frame, answer);
    match code {
        Code::Binary => w.buf.extend([sub, 0]),
        Code::Ascii => w.buf.extend(format!("{sub:02X}00").bytes()),
    }
    if head.frame == Frame::E4 {
        match code {
            Code::Binary => w.buf.extend(head.serial.to_le_bytes()),
            Code::Ascii => w.word(head.serial),
        }
        w.word(0);
    }
    w.byte(head.target.network);
    w.byte(head.target.station);
    w.word(head.target.module_io);
    w.byte(head.target.multidrop);
    let at = w.buf.len();
    w.word(0);
    let start = w.buf.len();
    body(&mut w);
    let len = (w.buf.len() - start) as u16;
    let mut patch = Writer {
        code,
        buf: Vec::with_capacity(4),
    };
    patch.word(len);
    w.buf[at..start].copy_from_slice(&patch.buf);
    w.buf
}

/// The code and frame a frame's first two bytes say, and whether it is an
/// answer.
pub(crate) fn sniff(first: [u8; 2]) -> Option<(Code, Frame, bool)> {
    Some(match first {
        [0x50, 0] => (Code::Binary, Frame::E3, false),
        [0x54, 0] => (Code::Binary, Frame::E4, false),
        [0xD0, 0] => (Code::Binary, Frame::E3, true),
        [0xD4, 0] => (Code::Binary, Frame::E4, true),
        [b'5', b'0'] => (Code::Ascii, Frame::E3, false),
        [b'5', b'4'] => (Code::Ascii, Frame::E4, false),
        [b'D', b'0'] => (Code::Ascii, Frame::E3, true),
        [b'D', b'4'] => (Code::Ascii, Frame::E4, true),
        _ => return None,
    })
}

/// Split a whole frame into its head and what follows the length,
/// checking the length.
pub(crate) fn parse(code: Code, frame: &[u8]) -> Result<(Head, bool, &[u8]), Error> {
    let first = frame
        .get(..2)
        .ok_or_else(|| Error::Protocol("it is cut short".into()))?;
    let (sniffed, kind, answer) = sniff([first[0], first[1]])
        .ok_or_else(|| Error::Protocol(format!("it starts {:02X} {:02X}", first[0], first[1])))?;
    if sniffed != code {
        return Err(Error::Protocol(match code {
            Code::Binary => "it is in ASCII, and binary was asked for".into(),
            Code::Ascii => "it is in binary, and ASCII was asked for".into(),
        }));
    }
    let mut r = Reader::new(code, frame);
    r.take(if code == Code::Binary { 2 } else { 4 })?;
    let mut serial = 0;
    if kind == Frame::E4 {
        serial = match code {
            Code::Binary => {
                let b = r.take(2)?;
                u16::from_le_bytes([b[0], b[1]])
            }
            Code::Ascii => r.word()?,
        };
        r.word()?;
    }
    let target = Target {
        network: r.byte()?,
        station: r.byte()?,
        module_io: r.word()?,
        multidrop: r.byte()?,
    };
    let len = usize::from(r.word()?);
    let rest = r.rest();
    if rest.len() != len {
        return Err(Error::Protocol(format!(
            "it says {len} bytes follow and {} do",
            rest.len()
        )));
    }
    Ok((
        Head {
            frame: kind,
            serial,
            target,
        },
        answer,
        rest,
    ))
}

/// The declared length in a frame's head, which is `head_len` long.
pub(crate) fn declared_len(code: Code, head: &[u8]) -> Result<usize, Error> {
    let mut r = Reader::new(code, head);
    let at = match code {
        Code::Binary => head.len() - 2,
        Code::Ascii => head.len() - 4,
    };
    r.pos = at;
    Ok(usize::from(r.word()?))
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
