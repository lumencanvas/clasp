//! A point's source: a node, then one of its objects, or its state or
//! emergencies.
//!
//! `5 6041` is object 0x6041 of node 5 (the index is hex, as CANopen
//! writes them, with or without `0x`); `5 6000.1`, `5 6000:1` or
//! `5 6000sub1` its subindex 1. With an EDS file, an object's name will do: `5 Statusword`,
//! `5 Read input 8 bit Input 1`. `sdo` at the end reads it with SDO
//! even when a PDO carries it. `5 state` is the node's NMT state from its
//! heartbeat, `5 emcy` its last emergency.

use std::fmt;

use super::eds::Files;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Object { index: u16, sub: u8 },
    State,
    Emcy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub node: u8,
    pub what: What,
    /// Read with SDO even when a PDO carries it.
    pub sdo: bool,
}

impl Source {
    pub fn parse(text: &str, eds: &Files) -> Result<Source, String> {
        let text = text.trim();
        let (node, rest) = text.split_once(char::is_whitespace).ok_or_else(|| {
            format!("{text:?}: give the node, then the object: 5 6041, 5 6000.1, 5 state")
        })?;
        let node = node_id(node)?;
        let mut rest = rest.trim();
        let mut sdo = false;
        if let Some(r) = rest
            .strip_suffix(" sdo")
            .or_else(|| rest.strip_suffix(" SDO"))
        {
            rest = r.trim_end();
            sdo = true;
        }
        let what = match rest.to_ascii_lowercase().as_str() {
            "state" | "nmt" => What::State,
            "emcy" | "emergency" => What::Emcy,
            _ => match object(rest) {
                Some((index, sub)) => What::Object { index, sub },
                None => {
                    let Some(dict) = eds.of(node) else {
                        return Err(format!(
                            "{rest:?} is not an object: give its index in hex, 6041 or 6000.1, or load the node's EDS file to name objects"
                        ));
                    };
                    let (index, sub) = dict.named(rest)?.ok_or_else(|| {
                        format!("the EDS file of node {node} has no object named {rest:?}")
                    })?;
                    What::Object { index, sub }
                }
            },
        };
        if sdo && !matches!(what, What::Object { .. }) {
            return Err(format!("{text:?}: only an object is read with SDO"));
        }
        Ok(Source { node, what, sdo })
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.what {
            What::Object { index, sub: 0 } => write!(f, "{} {index:04X}", self.node)?,
            What::Object { index, sub } => write!(f, "{} {index:04X}.{sub}", self.node)?,
            What::State => write!(f, "{} state", self.node)?,
            What::Emcy => write!(f, "{} emcy", self.node)?,
        }
        if self.sdo {
            f.write_str(" sdo")?;
        }
        Ok(())
    }
}

/// A node id: 1 to 127.
pub fn node_id(text: &str) -> Result<u8, String> {
    let t = text.trim();
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => t.parse::<u8>().ok(),
    };
    match n {
        Some(n @ 1..=127) => Ok(n),
        _ => Err(format!("{t:?} is not a node: CANopen nodes are 1 to 127")),
    }
}

/// `6041`, `0x6041`, `6000.1` or `6000:1` (the subindex in decimal,
/// unless `0x`), `6000sub1A` (in hex, as an EDS section names it).
fn object(text: &str) -> Option<(u16, u8)> {
    let t = text.trim();
    let (index, sub, hex_sub) = match t.split_once(['.', ':']) {
        Some((i, s)) => (i, Some(s), false),
        None => match t.to_ascii_lowercase().find("sub") {
            Some(at) => (&t[..at], Some(&t[at + 3..]), true),
            None => (t, None, false),
        },
    };
    let index = index.trim();
    let index = index
        .strip_prefix("0x")
        .or_else(|| index.strip_prefix("0X"))
        .unwrap_or(index);
    if index.is_empty() || index.len() > 4 || !index.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let index = u16::from_str_radix(index, 16).ok()?;
    let sub = match sub.map(str::trim) {
        None => 0,
        Some(s) => match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            Some(hex) => u8::from_str_radix(hex, 16).ok()?,
            None if hex_sub => u8::from_str_radix(s, 16).ok()?,
            None => s.parse().ok()?,
        },
    };
    Some((index, sub))
}
