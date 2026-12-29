//! J1939, the CAN dialect of trucks, buses, farm and construction
//! machines, gensets and marine engines. Messages are parameter groups
//! (PGNs) sent by a source address, so a point takes its message from any
//! source unless told which (`from 0`). Messages longer than a frame are
//! put back together from the transport protocol, broadcast or between
//! two nodes, by listening. The gateway reads the active and previous
//! trouble codes (DM1, DM2), the vehicle identification number and the
//! nodes on the bus by itself, and asks for a message sent only on
//! request when its point says `request`.

mod diag;
mod transport;

pub use diag::{by_address, claim, faults, vin};
pub use transport::{Assembler, Whole, LONGEST};

use super::dbc::FrameId;
use super::link::Frame;
use super::signal::Signal;

/// Parameter groups the gateway knows by itself.
pub const REQUEST: u32 = 0xEA00;
pub const ADDRESS_CLAIMED: u32 = 0xEE00;
pub const TP_CM: u32 = 0xEC00;
pub const TP_DT: u32 = 0xEB00;
pub const DM1: u32 = 0xFECA;
pub const DM2: u32 = 0xFECB;
pub const VI: u32 = 0xFEEC;

/// The address every node listens to.
pub const GLOBAL: u8 = 0xFF;
/// The address a node with none sends from.
pub const NULL: u8 = 0xFE;
/// The address the gateway sends from unless told: the first off-board
/// diagnostic and service tool's.
pub const SERVICE_TOOL: u8 = 0xF9;

/// The parts of a 29 bit J1939 frame identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id {
    pub priority: u8,
    pub pgn: u32,
    /// Where it goes: GLOBAL for a broadcast parameter group.
    pub da: u8,
    pub sa: u8,
}

impl Id {
    pub fn split(id: u32) -> Id {
        let priority = ((id >> 26) & 7) as u8;
        let pgn = (id >> 8) & 0x3FFFF;
        let sa = (id & 0xFF) as u8;
        if is_pdu1(pgn) {
            Id {
                priority,
                pgn: pgn & 0x3FF00,
                da: (pgn & 0xFF) as u8,
                sa,
            }
        } else {
            Id {
                priority,
                pgn,
                da: GLOBAL,
                sa,
            }
        }
    }

    pub fn join(self) -> u32 {
        let pgn = if is_pdu1(self.pgn) {
            (self.pgn & 0x3FF00) | u32::from(self.da)
        } else {
            self.pgn & 0x3FFFF
        };
        (u32::from(self.priority & 7) << 26) | (pgn << 8) | u32::from(self.sa)
    }
}

/// Whether a parameter group goes to one address (PDU1) rather than to
/// every node (PDU2).
pub fn is_pdu1(pgn: u32) -> bool {
    (pgn >> 8) & 0xFF < 240
}

/// A parameter group number as written, with a PDU1 group's destination
/// byte taken away.
pub fn pgn(n: u32) -> u32 {
    let n = n & 0x3FFFF;
    if is_pdu1(n) {
        n & 0x3FF00
    } else {
        n
    }
}

/// A source address as written: decimal, or hex with 0x.
pub fn address(text: &str) -> Result<u8, String> {
    let t = text.trim();
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => t.parse::<u8>(),
    }
    .map_err(|_| format!("{text:?} is not a source address from 0 to 253"))?;
    if n > 253 {
        return Err(format!(
            "{text:?} is not a source address: 254 is no address and 255 is every node"
        ));
    }
    Ok(n)
}

/// The messages the gateway reads by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    /// Active trouble codes and lamps (DM1), sent every second.
    Dm1,
    /// Previously active trouble codes (DM2), on request.
    Dm2,
    /// The vehicle identification number, on request.
    Vin,
    /// The nodes on the bus, from their address claims.
    Nodes,
}

impl Special {
    pub fn parse(text: &str) -> Option<Special> {
        Some(match text.to_ascii_lowercase().as_str() {
            "dm1" => Special::Dm1,
            "dm2" => Special::Dm2,
            "vin" => Special::Vin,
            "nodes" => Special::Nodes,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Special::Dm1 => "DM1",
            Special::Dm2 => "DM2",
            Special::Vin => "VIN",
            Special::Nodes => "nodes",
        }
    }

    pub fn pgn(self) -> u32 {
        match self {
            Special::Dm1 => DM1,
            Special::Dm2 => DM2,
            Special::Vin => VI,
            Special::Nodes => ADDRESS_CLAIMED,
        }
    }

    /// How often it is sent by itself.
    pub fn cycle_ms(self) -> Option<u64> {
        (self == Special::Dm1).then_some(1000)
    }

    /// Whether its point is a map by source address when no source is
    /// given.
    pub fn by_address(self) -> bool {
        self != Special::Vin
    }

    pub fn decode(self, data: &[u8]) -> Option<clasp_core::Value> {
        match self {
            Special::Dm1 | Special::Dm2 => Some(faults(data)),
            Special::Vin => vin(data).map(clasp_core::Value::String),
            Special::Nodes => claim(data),
        }
    }
}

/// A J1939 point's source: what it reads, then `from` a source address
/// and `request`, in either order, at the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub base: String,
    pub from: Option<u8>,
    pub request: bool,
}

impl Words {
    pub fn parse(text: &str) -> Result<Words, String> {
        let mut tokens: Vec<&str> = text.split_whitespace().collect();
        let (mut from, mut request) = (None, false);
        loop {
            match tokens.as_slice() {
                [.., last] if !request && last.eq_ignore_ascii_case("request") => {
                    request = true;
                    tokens.pop();
                }
                [.., word, sa] if from.is_none() && word.eq_ignore_ascii_case("from") => {
                    from = Some(address(sa)?);
                    tokens.truncate(tokens.len() - 2);
                }
                _ => break,
            }
        }
        if tokens.is_empty() {
            return Err(format!("{text:?}: say what the point reads"));
        }
        Ok(Words {
            base: tokens.join(" "),
            from,
            request,
        })
    }
}

/// Why a J1939 signal has no value: its raw bits say not available, or
/// error, as J1939 marks them (all ones, and all ones but the last for
/// fields under a byte; the top byte 0xFF and 0xFE for wider ones). A
/// signal with named values, a signed or float one, or a single bit is
/// taken as it is.
pub fn flag(signal: &Signal, data: &[u8]) -> Option<&'static str> {
    let l = &signal.layout;
    if !signal.values.is_empty() || l.signed || l.float || l.size < 2 {
        return None;
    }
    let raw = l.bits(data)?;
    let n = l.size;
    let (error, unavailable) = if n < 8 {
        let all = (1u64 << n) - 1;
        (all - 1, all)
    } else {
        (0xFEu64 << (n - 8), 0xFFu64 << (n - 8))
    };
    if raw >= unavailable {
        Some("the node sends it as not available")
    } else if raw >= error {
        Some("the node sends it as an error")
    } else {
        None
    }
}

/// A request for parameter group `pgn`, to every node.
pub fn request(pgn: u32, from: u8) -> Frame {
    Frame {
        id: FrameId {
            id: Id {
                priority: 6,
                pgn: REQUEST,
                da: GLOBAL,
                sa: from,
            }
            .join(),
            extended: true,
        },
        data: vec![pgn as u8, (pgn >> 8) as u8, (pgn >> 16) as u8],
        remote: false,
    }
}

#[cfg(test)]
mod tests;
