//! A bus's messages and signals, from a DBC file or written out in a
//! point's source, and a DBC file's signals as points.

use std::collections::HashSet;
use std::str::FromStr;

use can_dbc::{
    AttributeValue, ByteOrder, Dbc, MessageId, MultiplexIndicator, NumericValue,
    SignalExtendedValueType, ValueType,
};

use super::signal::{Layout, Mux, Signal};
use crate::browse::point_name;
use crate::point::PointConfig;

/// A frame's identifier: 11 bits, or 29 for an extended one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FrameId {
    pub id: u32,
    pub extended: bool,
}

impl std::fmt::Display for FrameId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.extended {
            write!(f, "0x{:08X}", self.id)
        } else {
            write!(f, "0x{:03X}", self.id)
        }
    }
}

/// A message: its frame, length, how often it is sent, and its signals.
#[derive(Clone, Debug)]
pub struct Message {
    pub name: String,
    pub frame: FrameId,
    pub len: usize,
    /// `GenMsgCycleTime`, when the DBC gives it.
    pub cycle_ms: Option<u64>,
    pub signals: Vec<Signal>,
    pub comment: Option<String>,
}

/// The messages a DBC file describes.
#[derive(Clone, Debug, Default)]
pub struct Database {
    pub messages: Vec<Message>,
}

impl Database {
    pub fn parse(text: &str) -> Result<Database, String> {
        let dbc = Dbc::from_str(text).map_err(|e| format!("dbc: {e}"))?;
        let mut messages = Vec::new();
        for m in &dbc.messages {
            let frame = match m.id {
                MessageId::Standard(id) => FrameId {
                    id: u32::from(id),
                    extended: false,
                },
                MessageId::Extended(id) => FrameId { id, extended: true },
                // VECTOR__INDEPENDENT_SIG_MSG holds signals of no frame.
                MessageId::IndependentSignals => continue,
            };
            let len = m.size as usize;
            let mut signals = Vec::new();
            for s in &m.signals {
                let float = matches!(
                    dbc.extended_value_type_for_signal(m.id, &s.name),
                    Some(
                        SignalExtendedValueType::IEEEfloat32Bit
                            | SignalExtendedValueType::IEEEdouble64bit
                    )
                );
                let layout = Layout {
                    start: s.start_bit as u32,
                    size: s.size as u32,
                    big_endian: s.byte_order == ByteOrder::BigEndian,
                    signed: s.value_type == ValueType::Signed,
                    float,
                    factor: if s.factor == 0.0 { 1.0 } else { s.factor },
                    offset: s.offset,
                };
                if !layout.fits(len.max(8)) {
                    return Err(format!(
                        "dbc: {}.{} does not fit its {len} byte frame",
                        m.name, s.name
                    ));
                }
                let (lo, hi) = (number(&s.min), number(&s.max));
                signals.push(Signal {
                    name: s.name.clone(),
                    layout,
                    range: (lo < hi).then_some([lo, hi]),
                    unit: s.unit.clone(),
                    values: dbc
                        .value_descriptions_for_signal(m.id, &s.name)
                        .map(|v| v.iter().map(|d| (d.id, d.description.clone())).collect())
                        .unwrap_or_default(),
                    mux: match s.multiplexer_indicator {
                        MultiplexIndicator::Multiplexor => Mux::Switch,
                        MultiplexIndicator::MultiplexedSignal(n)
                        | MultiplexIndicator::MultiplexorAndMultiplexedSignal(n) => Mux::When(n),
                        MultiplexIndicator::Plain => Mux::Plain,
                    },
                    comment: dbc.signal_comment(m.id, &s.name).map(str::to_string),
                });
            }
            let cycle_ms = match dbc.resolved_message_attribute(m.id, "GenMsgCycleTime") {
                Some(AttributeValue::Uint(n)) => Some(*n),
                Some(AttributeValue::Int(n)) if *n > 0 => Some(*n as u64),
                Some(AttributeValue::Double(n)) if *n > 0.0 => Some(*n as u64),
                _ => None,
            }
            .filter(|n| *n > 0);
            messages.push(Message {
                name: m.name.clone(),
                frame,
                len,
                cycle_ms,
                signals,
                comment: dbc.message_comment(m.id).map(str::to_string),
            });
        }
        Ok(Database { messages })
    }

    /// The message a source names: by name, or by its identifier.
    pub fn message(&self, name: &str) -> Option<&Message> {
        if let Some(m) = self.messages.iter().find(|m| m.name == name) {
            return Some(m);
        }
        let frame = frame_id(name).ok()?;
        self.messages.iter().find(|m| m.frame == frame)
    }

    /// Every signal as a point: read only, at the message's name and then
    /// the signal's, with the DBC's unit, range and comment.
    pub fn points(&self) -> Vec<PointConfig> {
        let mut taken = HashSet::new();
        let mut points = Vec::new();
        for m in &self.messages {
            let folder = point_name(&m.name, &mut HashSet::new());
            for s in &m.signals {
                let name = point_name(&format!("{}_{}", m.name, s.name), &mut taken);
                let leaf = point_name(&s.name, &mut HashSet::new());
                points.push(PointConfig {
                    address: Some(format!("{folder}/{leaf}")),
                    name,
                    source: format!("{}.{}", m.name, s.name),
                    unit: (!s.unit.is_empty()).then(|| s.unit.clone()),
                    range: s.range.filter(|_| s.values.is_empty()),
                    description: s.comment.clone(),
                    ..Default::default()
                });
            }
        }
        points
    }
}

fn number(n: &NumericValue) -> f64 {
    match n {
        NumericValue::Uint(n) => *n as f64,
        NumericValue::Int(n) => *n as f64,
        NumericValue::Double(n) => *n,
    }
}

/// A frame identifier as written: `0x123`, `291`, `0x18FEF100` (29 bits
/// since it is past 0x7FF), or with an `x` after it to say extended.
pub fn frame_id(text: &str) -> Result<FrameId, String> {
    let t = text.trim();
    let (t, forced) = match t.strip_suffix(['x', 'X']) {
        Some(rest) if rest.starts_with("0x") || rest.starts_with("0X") || !rest.is_empty() => {
            (rest, true)
        }
        _ => (t, false),
    };
    let id = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => t.parse::<u32>(),
    }
    .map_err(|_| format!("{text:?} is not a frame identifier such as 0x123"))?;
    // A DBC writes an extended identifier with its top bit set.
    let id = id & !0x8000_0000;
    if id > 0x1FFF_FFFF {
        return Err(format!("{text:?} is more than 29 bits"));
    }
    Ok(FrameId {
        id,
        extended: forced || id > 0x7FF,
    })
}

/// Where a point is: a signal of a DBC message, or one written out.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub frame: FrameId,
    pub signal: Signal,
    /// The message's length, for a frame the gateway sends.
    pub len: usize,
}

impl Source {
    /// `Message.Signal` (or `0x123.Signal`) from the DBC, or a signal
    /// written as a DBC does: `0x123 8|16@1- (0.1,0)`.
    pub fn parse(text: &str, dbc: Option<&Database>) -> Result<Source, String> {
        let text = text.trim();
        if let Some((at, rest)) = text.split_once(char::is_whitespace) {
            return written(at, rest.trim());
        }
        let Some((message, signal)) = text.split_once('.') else {
            return Err(format!(
                "{text:?}: give a signal of the DBC file, Message.Signal, or one written out, such as 0x123 8|16@1- (0.1,0)"
            ));
        };
        let dbc =
            dbc.ok_or_else(|| format!("{text:?} names a DBC signal, but no dbc file is given"))?;
        let m = dbc
            .message(message)
            .ok_or_else(|| format!("the DBC file has no message {message:?}"))?;
        let s = m
            .signals
            .iter()
            .find(|s| s.name == signal)
            .ok_or_else(|| format!("{} has no signal {signal:?}", m.name))?;
        Ok(Source {
            frame: m.frame,
            signal: s.clone(),
            len: m.len,
        })
    }
}

/// A signal written out: the frame, then `start|size@order sign`, then
/// `(factor,offset)` if not (1,0).
fn written(at: &str, rest: &str) -> Result<Source, String> {
    let frame = frame_id(at)?;
    let help = || {
        format!(
            "{rest:?}: write a signal as a DBC does, start|size@order sign (factor,offset), such as 8|16@1- (0.1,0)"
        )
    };
    let (bits, scale) = match rest.find('(') {
        Some(i) => (rest[..i].trim(), Some(rest[i..].trim())),
        None => (rest, None),
    };
    let (start, rest) = bits.split_once('|').ok_or_else(help)?;
    let (size, rest) = rest.split_once('@').ok_or_else(help)?;
    let rest = rest.trim();
    let order = rest.chars().next().ok_or_else(help)?;
    let sign = rest[1..].trim();
    let (factor, offset) = match scale {
        None => (1.0, 0.0),
        Some(s) => {
            let inner = s
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .ok_or_else(help)?;
            let (f, o) = inner.split_once(',').ok_or_else(help)?;
            (
                f.trim().parse::<f64>().map_err(|_| help())?,
                o.trim().parse::<f64>().map_err(|_| help())?,
            )
        }
    };
    let layout = Layout {
        start: start.trim().parse().map_err(|_| help())?,
        size: size.trim().parse().map_err(|_| help())?,
        big_endian: match order {
            '1' => false,
            '0' => true,
            _ => return Err(help()),
        },
        signed: match sign {
            "-" => true,
            "+" | "" => false,
            _ => return Err(help()),
        },
        float: false,
        factor: if factor == 0.0 { 1.0 } else { factor },
        offset,
    };
    if !layout.fits(8) {
        return Err(format!("{rest:?} does not fit an 8 byte frame"));
    }
    Ok(Source {
        frame,
        signal: Signal {
            name: String::new(),
            layout,
            range: None,
            unit: String::new(),
            values: Vec::new(),
            mux: Mux::Plain,
            comment: None,
        },
        len: 8,
    })
}
