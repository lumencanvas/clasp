//! A meter's readout as the gateway keeps it: its identity and status,
//! and every record with the words that name it and its value, owned, so
//! points can be matched against it after the frames are gone.

use clasp_core::Value;
use mbus_kit::vif::{Modifier, RecordError};
use mbus_kit::wired::Frame;
use mbus_kit::{Address, Application, Body, Function, Header, Record};
use std::collections::HashMap;

use super::source::{normalize, What};

/// What one readout of a meter said.
#[derive(Clone, Debug, Default)]
pub struct Telegrams {
    /// Who the meter is, from its first telegram's header.
    pub meter: Option<Address>,
    /// The primary address its frames came from.
    pub primary: Option<u8>,
    pub status: Option<u8>,
    pub access: Option<u8>,
    pub records: Vec<Rec>,
    /// Why the records stop where they do: a record that does not decode,
    /// records the meter sent encrypted, an error instead of records.
    pub cut: Option<String>,
}

/// One record.
#[derive(Clone, Debug, PartialEq)]
pub struct Rec {
    /// Its words, as a source names it (see [`key`]).
    pub key: String,
    /// The quantity's name, mbus-kit's.
    pub quantity: &'static str,
    pub value: Val,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// A number in the meter's unit (none for a count, a number, flags).
    Number {
        value: f64,
        unit: Option<String>,
        /// Whether it is a whole number as sent.
        whole: bool,
    },
    Text(String),
    /// The record carries no value.
    Empty,
    /// The meter says the value is not valid, or sent one that is not.
    Invalid(String),
}

impl Telegrams {
    /// The telegrams of one readout, each a whole frame.
    pub fn from_frames(frames: &[Vec<u8>]) -> Telegrams {
        let mut out = Telegrams::default();
        for frame in frames {
            if out.cut.is_some() {
                break;
            }
            let Ok(Some((Frame::Long { a, ci, data, .. }, _))) = Frame::parse(frame) else {
                out.cut = Some("a telegram is not a long frame".into());
                break;
            };
            out.primary.get_or_insert(a);
            match Application::parse(ci, data) {
                Ok(app) => out.take(&app),
                Err(e) => out.cut = Some(format!("a telegram does not decode: {e}")),
            }
        }
        out
    }

    fn take(&mut self, app: &Application<'_>) {
        if self.meter.is_none() {
            self.meter = app.meter();
        }
        let short = match &app.header {
            Header::Long(long) => Some(long.short),
            Header::Short(short) => Some(*short),
            Header::None => None,
        };
        if let Some(short) = short {
            self.status = Some(short.status);
            self.access = Some(short.access_number);
        }
        match &app.body {
            Body::Records(records) => {
                for record in records.clone() {
                    match record {
                        Ok(r) => self.records.push(rec(&r)),
                        Err(e) => {
                            self.cut = Some(format!(
                                "record {} does not decode: {e}",
                                self.records.len()
                            ));
                            return;
                        }
                    }
                }
            }
            Body::Encrypted(_) => {
                self.cut = Some(
                    "the meter sends its records encrypted, and the gateway takes no keys".into(),
                )
            }
            Body::ApplicationError(code) => {
                self.cut = Some(format!(
                    "the meter answered with an application error {code:02X?} instead of records"
                ))
            }
            Body::Alarm(code) => {
                self.cut = Some(format!(
                    "the meter answered with an alarm {code:02X?} instead of records"
                ))
            }
            _ => self.cut = Some("the meter's telegram holds no records".into()),
        }
    }

    /// The record `what` names: the first with its words, or the Nth.
    pub fn find(&self, what: &What) -> Option<&Rec> {
        match what {
            What::Record(key) => self.records.iter().find(|r| r.key == *key),
            What::Index(n) => self.records.get(*n),
            What::Status | What::Meter => None,
        }
    }

    /// Why the meter's values may be wrong, from its status byte.
    pub fn trouble(&self) -> Option<&'static str> {
        let status = self.status?;
        if status & 0x08 != 0 {
            Some("the meter reports a permanent error")
        } else if status & 0x10 != 0 {
            Some("the meter reports a temporary error")
        } else if status & 0x03 == 0x02 {
            Some("the meter reports an application error")
        } else if status & 0x03 == 0x03 {
            Some("the meter reports an abnormal situation")
        } else {
            None
        }
    }

    /// The `status` point's value.
    pub fn status_value(&self) -> Option<Value> {
        let status = self.status?;
        let mut map = HashMap::new();
        map.insert("code".into(), Value::Int(i64::from(status)));
        let application = match status & 0x03 {
            0 => "ok",
            1 => "busy",
            2 => "error",
            _ => "abnormal",
        };
        map.insert("application".into(), Value::String(application.into()));
        map.insert("power_low".into(), Value::Bool(status & 0x04 != 0));
        map.insert("permanent_error".into(), Value::Bool(status & 0x08 != 0));
        map.insert("temporary_error".into(), Value::Bool(status & 0x10 != 0));
        map.insert("manufacturer".into(), Value::Int(i64::from(status >> 5)));
        Some(Value::Map(map))
    }

    /// The `meter` point's value: who answered.
    pub fn meter_value(&self) -> Option<Value> {
        let meter = self.meter?;
        let mut map = HashMap::new();
        let id = match meter.id_number() {
            Some(n) => format!("{n:08}"),
            None => {
                let [a, b, c, d] = meter.id;
                format!("{d:02X}{c:02X}{b:02X}{a:02X}")
            }
        };
        map.insert("id".into(), Value::String(id));
        map.insert(
            "manufacturer".into(),
            Value::String(meter.manufacturer.to_string()),
        );
        map.insert("medium".into(), Value::String(meter.medium.to_string()));
        map.insert("version".into(), Value::Int(i64::from(meter.version)));
        if let Some(a) = self.primary {
            map.insert("address".into(), Value::Int(i64::from(a)));
        }
        if let Some(n) = self.access {
            map.insert("access".into(), Value::Int(i64::from(n)));
        }
        Some(Value::Map(map))
    }
}

/// The words that name a record: its quantity, the modifiers that set it
/// apart, its function and its storage, tariff and subunit, the defaults
/// (instantaneous, 0) left out. A record error is not part of its name.
pub fn key(r: &Record<'_>) -> String {
    let mut words = vec![r.description().kind.name().to_string()];
    for m in r.vib.modifiers() {
        if !matches!(m, Modifier::Scale(_) | Modifier::Error(_)) {
            words.push(m.to_string());
        }
    }
    if r.dib.function != Function::Instantaneous {
        words.push(r.dib.function.to_string());
    }
    if r.dib.storage != 0 {
        words.push(format!("storage {}", r.dib.storage));
    }
    if r.dib.tariff != 0 {
        words.push(format!("tariff {}", r.dib.tariff));
    }
    if r.dib.subunit != 0 {
        words.push(format!("subunit {}", r.dib.subunit));
    }
    normalize(&words.join(" "))
}

fn rec(r: &Record<'_>) -> Rec {
    Rec {
        key: key(r),
        quantity: r.description().kind.name(),
        value: val(r),
    }
}

fn val(r: &Record<'_>) -> Val {
    use mbus_kit::Value as V;
    let error = r.vib.modifiers().find_map(|m| match m {
        Modifier::Error(e @ RecordError(1..)) => Some(e),
        _ => None,
    });
    if let Some(e) = error {
        return Val::Invalid(match e.name() {
            Some(name) => format!("the meter flags the record: {name}"),
            None => format!("the meter flags the record with error 0x{:02x}", e.0),
        });
    }
    if let Some(q) = r.quantity() {
        let unit = match q.unit {
            Some(u) => Some(u.symbol().to_string()),
            None => r.vib.plain_text().map(|t| {
                // A plain-text unit is sent last character first.
                t.iter().rev().map(|&b| char::from(b)).collect::<String>()
            }),
        };
        return Val::Number {
            value: decimal(q.mantissa, q.exponent),
            unit,
            whole: q.exponent >= 0,
        };
    }
    match r.value {
        V::None => Val::Empty,
        V::InvalidBcd(bytes) => Val::Invalid(format!(
            "the meter sent {bytes:02X?}, a BCD number with digits that are not 0 to 9: an error code"
        )),
        V::Date(d) if !d.is_valid() => Val::Invalid("the meter's date is not set".into()),
        V::Date(d) => Val::Text(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        V::Time(t) => Val::Text(format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)),
        V::DateTime(dt) if !dt.is_valid() => {
            Val::Invalid("the meter's clock is not set".into())
        }
        V::DateTime(dt) => {
            let (d, t) = (dt.date, dt.time);
            let mut text = format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}",
                d.year, d.month, d.day, t.hour, t.minute
            );
            if dt.has_seconds {
                text.push_str(&format!(":{:02}", t.second));
            }
            Val::Text(text)
        }
        V::Text(_) => Val::Text(r.value.to_string()),
        V::Bytes(bytes) => Val::Text(bytes.iter().map(|b| format!("{b:02X}")).collect()),
        V::Real32(_) if r.value.as_decimal().is_none() => {
            Val::Invalid("the meter sent a real that is not a number".into())
        }
        other => match other.as_decimal() {
            Some((m, e)) => Val::Number {
                value: decimal(m, e),
                unit: None,
                whole: e >= 0,
            },
            None => Val::Text(other.to_string()),
        },
    }
}

/// `m × 10^e` as near as an f64 gets: dividing by an exact power of ten
/// for a negative exponent, so 12345 × 10^-3 is 12.345.
fn decimal(m: i128, e: i8) -> f64 {
    let m = m as f64;
    if e < 0 {
        m / 10f64.powi(-i32::from(e))
    } else {
        m * 10f64.powi(i32::from(e))
    }
}
