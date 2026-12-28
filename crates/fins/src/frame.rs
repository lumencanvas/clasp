//! FINS frames, and the FINS/TCP framing around them.
//!
//! A FINS frame is a ten-byte header (who sends, who receives, a service
//! id), a command code, and the command's data. An answer has the same
//! header with the two nodes swapped, the command code again, and a
//! two-byte end code before its data. Every number is big endian.

use crate::error::Error;

/// Memory area read.
pub const MEMORY_READ: u16 = 0x0101;
/// Memory area write.
pub const MEMORY_WRITE: u16 = 0x0102;
/// Controller data read: the CPU's model and version.
pub const CONTROLLER_READ: u16 = 0x0501;

/// How long a FINS header is.
pub const HEADER_LEN: usize = 10;

/// The information control field of a command that wants an answer.
const ICF_COMMAND: u8 = 0x80;
/// The bit that marks an answer.
const ICF_ANSWER: u8 = 0x40;
/// Gateways a frame may pass: two, as Omron's own tools send.
const GCT: u8 = 0x02;

/// FINS/TCP commands.
pub const TCP_NODE_REQUEST: u32 = 0;
pub const TCP_NODE_ANSWER: u32 = 1;
pub const TCP_FRAME: u32 = 2;
/// How long a FINS/TCP header is: `FINS`, the length, command, error.
pub const TCP_HEADER_LEN: usize = 16;

/// A FINS address: a network (0 for this one), a node on it, and a unit
/// in the node (0 for the CPU).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Node {
    pub network: u8,
    pub node: u8,
    pub unit: u8,
}

/// One frame, command or answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub answer: bool,
    pub to: Node,
    pub from: Node,
    pub sid: u8,
    pub command: u16,
    /// An answer's end code, without the flag bits.
    pub end: u16,
    pub data: Vec<u8>,
}

/// A command frame from `from` to `to`.
pub fn command(to: Node, from: Node, sid: u8, command: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 2 + data.len());
    out.extend_from_slice(&[
        ICF_COMMAND,
        0,
        GCT,
        to.network,
        to.node,
        to.unit,
        from.network,
        from.node,
        from.unit,
        sid,
    ]);
    out.extend_from_slice(&command.to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// The answer to `asked`, with end code `end` and `data`.
#[cfg(any(test, feature = "server"))]
pub fn answer(asked: &Frame, end: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 4 + data.len());
    out.extend_from_slice(&[
        ICF_COMMAND | ICF_ANSWER,
        0,
        GCT,
        asked.from.network,
        asked.from.node,
        asked.from.unit,
        asked.to.network,
        asked.to.node,
        asked.to.unit,
        asked.sid,
    ]);
    out.extend_from_slice(&asked.command.to_be_bytes());
    out.extend_from_slice(&end.to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Read a frame.
pub fn parse(bytes: &[u8]) -> Result<Frame, Error> {
    if bytes.len() < HEADER_LEN + 2 {
        return Err(Error::Protocol(format!(
            "{} bytes, shorter than a FINS header",
            bytes.len()
        )));
    }
    let answer = bytes[0] & ICF_ANSWER != 0;
    let node = |at: usize| Node {
        network: bytes[at],
        node: bytes[at + 1],
        unit: bytes[at + 2],
    };
    let command = u16::from_be_bytes([bytes[10], bytes[11]]);
    let (end, data) = if answer {
        let code = bytes
            .get(12..14)
            .ok_or_else(|| Error::Protocol("an answer without its end code".into()))?;
        // The top bit of the main code says a relay failed on the way, and
        // the top two of the sub code report a CPU error the request did not
        // cause: the request itself is what the rest says.
        let end = u16::from(code[0] & 0x7F) << 8 | u16::from(code[1] & 0x3F);
        (end, bytes[14..].to_vec())
    } else {
        (0, bytes[12..].to_vec())
    };
    Ok(Frame {
        answer,
        to: node(3),
        from: node(6),
        sid: bytes[9],
        command,
        end,
        data,
    })
}

/// Where a memory area read or write starts: the area code, the word,
/// and the bit (0 for words).
pub fn address(out: &mut Vec<u8>, code: u8, word: u32, bit: u8) {
    out.push(code);
    out.extend_from_slice(&(word as u16).to_be_bytes());
    out.push(bit);
}

/// A FINS/TCP message: `FINS`, the length of what follows it, the
/// command, an error code of 0, and `payload`.
pub fn tcp(command: u32, payload: &[u8]) -> Vec<u8> {
    tcp_with_error(command, 0, payload)
}

/// A FINS/TCP message with an error code.
pub fn tcp_with_error(command: u32, error: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(TCP_HEADER_LEN + payload.len());
    out.extend_from_slice(b"FINS");
    out.extend_from_slice(&(8 + payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&command.to_be_bytes());
    out.extend_from_slice(&error.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// A FINS/TCP header: how many bytes follow it, its command, its error.
pub fn tcp_header(head: &[u8; TCP_HEADER_LEN]) -> Result<(usize, u32, u32), Error> {
    if &head[..4] != b"FINS" {
        return Err(Error::Protocol(
            "a FINS/TCP message does not start with FINS".into(),
        ));
    }
    let word = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let len = word(4);
    if !(8..=8 + 4096).contains(&len) {
        return Err(Error::Protocol(format!("a FINS/TCP length of {len}")));
    }
    Ok((len as usize - 8, word(8), word(12)))
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
