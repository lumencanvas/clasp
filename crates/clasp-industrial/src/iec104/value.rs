//! IEC 104 information as CLASP values, its quality as the gateway's, and
//! values as commands.

use clasp_core::Value;
use iec60870::station::{Command, CommandKind, Value as Info};
use iec60870::types::{DoublePointValue, Normalized, StepDirection};
use iec60870::Quality;

use crate::datatype::Kind;
use crate::driver::Reading;

/// The reading of `info`: its value, uncertain or bad as its quality says.
pub fn reading(info: &Info) -> Reading {
    let value = match info {
        Info::Single(v) => Value::Bool(v.value()),
        Info::Double(v) => match v.value() {
            DoublePointValue::On => Value::Bool(true),
            DoublePointValue::Off => Value::Bool(false),
            DoublePointValue::Intermediate => {
                return Reading::Bad("between positions (intermediate)".into())
            }
            DoublePointValue::Indeterminate => {
                return Reading::Bad("in no position (indeterminate, faulty)".into())
            }
        },
        Info::Step(v) if v.transient => {
            return Reading::Uncertain(
                Value::Int(i64::from(v.value)),
                "moving between steps (transient)".into(),
            )
        }
        Info::Step(v) => Value::Int(i64::from(v.value)),
        Info::Bitstring(v) => Value::Int(i64::from(v.value)),
        Info::Normalized(v) => Value::Float(round(v.value.to_f32())),
        Info::NormalizedRaw(v) => Value::Float(round(v.to_f32())),
        Info::Scaled(v) => Value::Int(i64::from(v.value)),
        Info::Float(v) => Value::Float(round(v.value)),
        Info::Counter(v) => {
            if v.invalid() {
                return Reading::Bad("the counter reading is invalid (IV)".into());
            }
            let value = Value::Int(i64::from(v.value()));
            if v.carry() {
                return Reading::Uncertain(value, "the counter overflowed (CY)".into());
            }
            if v.adjusted() {
                return Reading::Uncertain(value, "the counter was adjusted (CA)".into());
            }
            return Reading::Good(value);
        }
        other => Value::String(format!("{other:?}")),
    };
    match info.quality() {
        Some(q) => with_quality(value, q),
        None => Reading::Good(value),
    }
}

/// A float32 as the shortest number that is that float32 (11.02, not
/// 11.020000457763672).
fn round(x: f32) -> f64 {
    format!("{x}").parse().unwrap_or(f64::from(x))
}

fn with_quality(value: Value, q: Quality) -> Reading {
    if q.is_good() {
        return Reading::Good(value);
    }
    if q.is_invalid() {
        return Reading::Bad("invalid (IV)".into());
    }
    let mut why = Vec::new();
    if q.is_not_topical() {
        why.push("not topical (NT): not updated by its source lately");
    }
    if q.is_substituted() {
        why.push("substituted (SB) by an operator or another source");
    }
    if q.is_blocked() {
        why.push("blocked (BL)");
    }
    if q.is_overflow() {
        why.push("overflow (OV)");
    }
    Reading::Uncertain(value, why.join(", "))
}

/// The kind a written point's value is, for ranges and scales.
pub fn kind(command: CommandKind) -> Kind {
    match command {
        CommandKind::Single | CommandKind::Double => Kind::Bool,
        CommandKind::Step | CommandKind::Scaled => Kind::Int16,
        CommandKind::Normalized | CommandKind::Float => Kind::Float32,
        CommandKind::Bitstring => Kind::Uint32,
    }
}

/// The command a write of `value` sends.
pub fn command(kind: CommandKind, value: &Value) -> Result<Command, String> {
    let number = || {
        value.as_f64().ok_or_else(|| {
            format!(
                "a {} command takes a number, not {value:?}",
                super::source::name(kind)
            )
        })
    };
    let on = || match value {
        Value::Bool(b) => Ok(*b),
        Value::Int(i) => Ok(*i != 0),
        Value::Float(f) if f.is_nan() => Err("NaN is not on or off".into()),
        Value::Float(f) => Ok(*f != 0.0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "close" | "closed" | "1" => Ok(true),
            "off" | "false" | "open" | "0" => Ok(false),
            _ => Err(format!("{s:?} is not on or off")),
        },
        other => Err(format!("a switch command takes on or off, not {other:?}")),
    };
    Ok(match kind {
        CommandKind::Single => Command::single(on()?),
        CommandKind::Double => Command::double(if on()? {
            DoublePointValue::On
        } else {
            DoublePointValue::Off
        }),
        CommandKind::Step => {
            let higher = match value {
                Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                    "higher" | "up" | "raise" => true,
                    "lower" | "down" => false,
                    _ => return Err(format!("{s:?} is not higher or lower")),
                },
                _ => {
                    let n = number()?;
                    if n == 0.0 {
                        return Err("a step is higher (1) or lower (-1), not 0".into());
                    }
                    n > 0.0
                }
            };
            Command::step(if higher {
                StepDirection::Higher
            } else {
                StepDirection::Lower
            })
        }
        CommandKind::Normalized => {
            let n = number()?;
            if !(-1.0..1.0).contains(&n) {
                return Err(format!(
                    "a normalized set point is from -1 to under 1, not {n}"
                ));
            }
            Command::setpoint_normalized(Normalized::from_f32(n as f32))
        }
        CommandKind::Scaled => {
            let n = number()?;
            if n.fract() != 0.0 || n < f64::from(i16::MIN) || n > f64::from(i16::MAX) {
                return Err(format!(
                    "a scaled set point is a whole number from -32768 to 32767, not {n}"
                ));
            }
            Command::setpoint_scaled(n as i16)
        }
        CommandKind::Float => {
            let n = number()?;
            if !n.is_finite() || n.abs() > f64::from(f32::MAX) {
                return Err(format!("{n} does not fit a short float"));
            }
            Command::setpoint_float(n as f32)
        }
        CommandKind::Bitstring => {
            let n = number()?;
            if n.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&n) {
                return Err(format!(
                    "a bitstring is a whole number from 0 to {}, not {n}",
                    u32::MAX
                ));
            }
            Command::bitstring(n as u32)
        }
    })
}
