//! Points: one value on a device, and how it shows up as a CLASP param.

use clasp_core::Value;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::datatype::{Kind, Order};

/// A point as a config writes it. Only `name` and `source` are needed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointConfig {
    /// Unique on the device. The point's address is the device's
    /// namespace plus `address`, or plus `name` when there is no `address`.
    pub name: String,
    /// Where under the namespace, such as `tank/level`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Where on the device, in the protocol's own syntax.
    pub source: String,
    /// The data type (see [`Kind::parse`]). Without one the driver picks:
    /// bool for a bit, uint16 for a Modbus register.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// For a string, its length in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u16>,
    /// Byte and word order: ABCD (default), CDAB, BADC or DCBA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<ScaleConfig>,
    /// Publish a change only when it is at least this big: a number, in
    /// the point's units, or a percent of `range` such as `"2%"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadband: Option<DeadbandConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// The lowest and highest values it takes, in its units. Writes
    /// outside it are refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    /// `read` (default), `write` or `readwrite`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    /// The poll group: how often it is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// A write must follow arming the point (setting `_arm/<name>` true)
    /// within this many seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A linear scale from the device's raw value to engineering units:
/// `gain` and `offset`, or two raw values and what they mean.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScaleConfig {
    Map {
        raw: [f64; 2],
        eng: [f64; 2],
    },
    Linear {
        #[serde(default = "one")]
        gain: f64,
        #[serde(default)]
        offset: f64,
    },
}

fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeadbandConfig {
    Absolute(f64),
    Text(String),
}

/// Whether a point is read, written or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    ReadWrite,
}

impl Access {
    pub fn parse(text: &str) -> Result<Access, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "read" | "r" | "ro" | "readonly" => Ok(Access::Read),
            "write" | "w" | "wo" | "writeonly" => Ok(Access::Write),
            "readwrite" | "rw" | "read-write" | "read_write" => Ok(Access::ReadWrite),
            other => Err(format!("access {other:?} is not read, write or readwrite")),
        }
    }

    pub fn readable(&self) -> bool {
        !matches!(self, Access::Write)
    }

    pub fn writable(&self) -> bool {
        !matches!(self, Access::Read)
    }

    /// As ANNOUNCE says it.
    pub fn announced(&self) -> &'static str {
        match self {
            Access::Read => "r",
            Access::Write => "w",
            Access::ReadWrite => "rw",
        }
    }
}

/// `engineering = raw * gain + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub gain: f64,
    pub offset: f64,
}

impl Scale {
    pub fn from_config(config: &ScaleConfig) -> Result<Scale, String> {
        let scale = match config {
            ScaleConfig::Linear { gain, offset } => Scale {
                gain: *gain,
                offset: *offset,
            },
            ScaleConfig::Map { raw, eng } => {
                if raw[0] == raw[1] {
                    return Err("a scale's two raw values must differ".into());
                }
                let gain = (eng[1] - eng[0]) / (raw[1] - raw[0]);
                Scale {
                    gain,
                    offset: eng[0] - raw[0] * gain,
                }
            }
        };
        if !scale.gain.is_finite() || scale.gain == 0.0 || !scale.offset.is_finite() {
            return Err("a scale needs a gain other than 0".into());
        }
        Ok(scale)
    }

    /// The raw value in engineering units.
    pub fn apply(&self, raw: &Value) -> Value {
        match raw.as_f64() {
            Some(n) => Value::Float(n * self.gain + self.offset),
            None => raw.clone(),
        }
    }

    /// An engineering value back to raw, for a write.
    pub fn unapply(&self, value: &Value) -> Result<Value, String> {
        match value.as_f64() {
            Some(n) => Ok(Value::Float((n - self.offset) / self.gain)),
            None => Err("expects a number".into()),
        }
    }
}

/// A point, resolved against its device.
#[derive(Clone, Debug)]
pub struct Point {
    pub name: String,
    /// Its full CLASP address.
    pub address: String,
    pub source: String,
    /// Its data type: the one its config names or the protocol's default.
    /// None when the device says it at run time (a typed protocol such as
    /// OPC UA, and no `type` given).
    pub kind: Option<Kind>,
    pub order: Order,
    pub scale: Option<Scale>,
    /// The smallest change published, in engineering units. 0 publishes
    /// every change.
    pub deadband: f64,
    pub unit: Option<String>,
    pub range: Option<(f64, f64)>,
    pub access: Access,
    /// Index into the device's poll groups.
    pub group: usize,
    pub arm: Option<Duration>,
    pub description: Option<String>,
}

impl Point {
    /// The engineering value of what the device holds.
    pub fn from_raw(&self, raw: Value) -> Value {
        match &self.scale {
            Some(scale) => scale.apply(&raw),
            None => raw,
        }
    }

    /// Whether `next` differs enough from `last` to publish.
    pub fn changed(&self, last: Option<&Value>, next: &Value) -> bool {
        let Some(last) = last else {
            return true;
        };
        match (last.as_f64(), next.as_f64()) {
            (Some(a), Some(b)) if self.deadband > 0.0 => (a - b).abs() >= self.deadband,
            _ => last != next,
        }
    }

    /// The raw value to write for `value`, refusing one outside the
    /// point's range or of the wrong type.
    pub fn to_raw(&self, value: &Value) -> Result<Value, String> {
        // Never written: no device takes them as meant, and a NaN reads as
        // true where a value is a switch.
        if let Value::Float(f) = value {
            if !f.is_finite() {
                return Err("expects a number, not NaN or infinity".into());
            }
        }
        if let Some((low, high)) = self.range {
            // A range is a number's: true and false count as 1 and 0, text
            // must be a number.
            let n = match value {
                Value::Bool(b) => Some(f64::from(u8::from(*b))),
                Value::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
                other => other.as_f64(),
            };
            match n {
                Some(n) if n >= low && n <= high => {}
                _ => return Err(format!("expects a value from {low} to {high}")),
            }
        }
        match &self.scale {
            Some(scale) => scale.unapply(value),
            None => Ok(value.clone()),
        }
    }
}
