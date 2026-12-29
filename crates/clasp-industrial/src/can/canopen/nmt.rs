//! Network management (CiA 301 section 7.2.8): the commands that start
//! and stop nodes, the heartbeat and boot-up messages that say what state
//! each is in, SYNC, and the emergency messages nodes send.

use clasp_core::Value;
use std::collections::HashMap;

use super::super::dbc::FrameId;
use super::super::link::Frame;

/// A heartbeat or boot-up message's COB-ID base: 0x700 plus the node.
pub const HEARTBEAT: u32 = 0x700;
/// An emergency message's COB-ID base: 0x80 plus the node.
pub const EMCY: u32 = 0x080;
/// SYNC's COB-ID.
pub const SYNC: u32 = 0x080;

/// The state a heartbeat byte says.
pub fn state_name(byte: u8) -> String {
    match byte & 0x7F {
        0x00 => "boot-up".into(),
        0x04 => "stopped".into(),
        0x05 => "operational".into(),
        0x7F => "pre-operational".into(),
        other => format!("unknown state 0x{other:02X}"),
    }
}

fn standard(id: u32, data: Vec<u8>) -> Frame {
    Frame {
        id: FrameId {
            id,
            extended: false,
        },
        data,
        remote: false,
    }
}

/// An NMT command to `node`: 0x01 start, 0x02 stop, 0x80 enter
/// pre-operational, 0x81 reset, 0x82 reset communication.
pub fn command(command: u8, node: u8) -> Frame {
    standard(0x000, vec![command, node])
}

/// The NMT command that puts `node` in the operational state, where it
/// sends its PDOs.
pub fn start(node: u8) -> Frame {
    command(0x01, node)
}

/// A SYNC message, which synchronous PDOs are sent on.
pub fn sync() -> Frame {
    standard(SYNC, Vec::new())
}

/// A frame on the SDO server of `node`.
pub fn sdo_request(node: u8, data: [u8; 8]) -> Frame {
    standard(super::sdo::asks(node), data.to_vec())
}

/// An emergency message as a value: its error code, the error register,
/// the maker's own five bytes, and what the code's class means. Code 0
/// is the node saying its errors are gone.
pub fn emergency(data: &[u8]) -> Option<Value> {
    if data.len() < 3 {
        return None;
    }
    let code = u16::from_le_bytes([data[0], data[1]]);
    let register = data[2];
    let mut map = HashMap::new();
    map.insert("code".to_string(), Value::Int(i64::from(code)));
    map.insert("register".to_string(), Value::Int(i64::from(register)));
    map.insert(
        "data".to_string(),
        Value::String(data[3..].iter().map(|b| format!("{b:02X}")).collect()),
    );
    map.insert("text".to_string(), Value::String(meaning(code).into()));
    map.insert("active".to_string(), Value::Bool(code != 0));
    Some(Value::Map(map))
}

/// What an emergency error code's class means (CiA 301 table 21).
fn meaning(code: u16) -> &'static str {
    match code {
        0x0000 => "no error, or errors reset",
        0x8110 => "CAN overrun: messages lost",
        0x8120 => "CAN in error passive mode",
        0x8130 => "life guard or heartbeat error",
        0x8140 => "recovered from bus off",
        0x8150 => "CAN-ID collision",
        0x8210 => "a PDO not processed: its length is wrong",
        0x8220 => "a PDO longer than its mapping",
        0x8240 => "an unexpected SYNC data length",
        0x8250 => "an RPDO timed out",
        _ => match code >> 8 {
            0x10 => "generic error",
            0x20..=0x23 => "current",
            0x30..=0x33 => "voltage",
            0x40..=0x42 => "temperature",
            0x50 => "device hardware",
            0x60..=0x63 => "device software",
            0x70 => "additional modules",
            0x80..=0x84 => "monitoring",
            0x90 => "external error",
            0xF0 => "additional functions",
            0xFF => "device specific",
            _ => "an error code CiA 301 does not name",
        },
    }
}
