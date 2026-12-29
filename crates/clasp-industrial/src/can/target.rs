//! What a CAN gateway's point reads: a signal of a frame, a signal of a
//! J1939 parameter group, or a J1939 message the gateway knows itself.

use super::dbc::{FrameId, Source};
use super::j1939::{self, Id, Special, Words};
use super::settings::Settings;

/// Which messages a point's are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The frames with this identifier.
    Frame(FrameId),
    /// A J1939 parameter group, from one source address or any.
    Pgn(u32, Option<u8>),
}

#[derive(Clone, Debug)]
pub enum Target {
    Signal(Source),
    Special(Special),
}

#[derive(Clone, Debug)]
pub struct Point {
    pub key: Key,
    pub target: Target,
    /// The frame a write sends, for a signal.
    pub send: Option<FrameId>,
    /// Whether the gateway asks for its message every so often.
    pub request: bool,
}

impl Point {
    pub fn parse(text: &str, settings: &Settings) -> Result<Point, String> {
        let dbc = settings.dbc.as_deref();
        let frame = |source: Source| -> Result<Point, String> {
            if source.len > 8 && settings.j1939.is_none() {
                return Err(format!(
                    "{text}: a {} byte frame is CAN FD, which is not taken yet",
                    source.len
                ));
            }
            Ok(Point {
                key: Key::Frame(source.frame),
                send: Some(source.frame),
                target: Target::Signal(source),
                request: false,
            })
        };
        let Some(j) = &settings.j1939 else {
            return frame(Source::parse(text, dbc)?);
        };
        let words = Words::parse(text)?;
        if let Some(special) = Special::parse(&words.base) {
            if words.request {
                return Err(format!(
                    "{text:?}: the gateway asks for {} by itself; take away request",
                    special.name()
                ));
            }
            if special == Special::Nodes && words.from.is_some() {
                return Err(format!("{text:?}: nodes is every node, from no one source"));
            }
            return Ok(Point {
                key: Key::Pgn(special.pgn(), words.from),
                target: Target::Special(special),
                send: None,
                request: false,
            });
        }
        let source = Source::parse(&words.base, dbc)?;
        let written = words.base.contains(char::is_whitespace);
        let id = if written && source.frame.id <= 0x3FFFF {
            // Written out, a number this small is a parameter group.
            Id {
                priority: 6,
                pgn: j1939::pgn(source.frame.id),
                da: j1939::GLOBAL,
                sa: j.address,
            }
        } else if source.frame.extended {
            Id {
                sa: j.address,
                ..Id::split(source.frame.id)
            }
        } else {
            // An 11 bit frame on a J1939 bus is a plain CAN one.
            if words.from.is_some() || words.request {
                return Err(format!(
                    "{text:?}: an 11 bit frame has no source address and is not requested"
                ));
            }
            return frame(source);
        };
        let id = match words.from {
            Some(to) if j1939::is_pdu1(id.pgn) => Id { da: to, ..id },
            _ => id,
        };
        Ok(Point {
            key: Key::Pgn(id.pgn, words.from),
            send: Some(FrameId {
                id: id.join(),
                extended: true,
            }),
            target: Target::Signal(source),
            request: words.request,
        })
    }

    /// The parameter group the gateway asks for, the address it asks
    /// from, and whether again every so often (or once a connection).
    pub fn ask(&self, address: u8) -> Option<(u32, u8, bool)> {
        match (&self.target, self.key) {
            (Target::Special(Special::Vin), _) => Some((j1939::VI, address, false)),
            // Anyone may ask for address claims before claiming one.
            (Target::Special(Special::Nodes), _) => {
                Some((j1939::ADDRESS_CLAIMED, j1939::NULL, false))
            }
            (Target::Special(Special::Dm2), _) => Some((j1939::DM2, address, true)),
            (Target::Signal(_), Key::Pgn(pgn, _)) if self.request => Some((pgn, address, true)),
            _ => None,
        }
    }
}
