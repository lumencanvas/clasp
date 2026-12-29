//! A CAN signal's place in its frame, and its value: bits in Intel (little
//! endian) or Motorola (big endian) order as DBC files number them, the
//! factor and offset, and the value table that names raw values.

use clasp_core::Value;

use crate::datatype::Kind;

/// Where a signal's bits are and what they mean, as a DBC `SG_` line
/// gives them: `start|size@order sign (factor,offset)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// The DBC start bit: the lowest bit for Intel order, the highest for
    /// Motorola order, numbered 0 to 7 in the first byte, 8 to 15 in the
    /// next and so on.
    pub start: u32,
    pub size: u32,
    pub big_endian: bool,
    pub signed: bool,
    /// An IEEE float of 32 or 64 bits (DBC `SIG_VALTYPE_`), not an integer.
    pub float: bool,
    pub factor: f64,
    pub offset: f64,
}

/// A signal: its layout and what the DBC says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub name: String,
    pub layout: Layout,
    /// The physical range, when the DBC gives one (min below max).
    pub range: Option<[f64; 2]>,
    pub unit: String,
    /// Names of raw values (DBC `VAL_`).
    pub values: Vec<(i128, String)>,
    pub mux: Mux,
    pub comment: Option<String>,
}

/// A signal's part in multiplexing: the switch, or present only when the
/// switch has one value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mux {
    Plain,
    Switch,
    When(u64),
}

impl Layout {
    /// The bit positions, in the order the raw value's bits are taken:
    /// least significant first for Intel, most significant first for
    /// Motorola.
    fn positions(&self) -> Vec<u32> {
        if !self.big_endian {
            return (self.start..self.start + self.size).collect();
        }
        let mut at = self.start;
        let mut out = Vec::with_capacity(self.size as usize);
        for _ in 0..self.size {
            out.push(at);
            at = if at.is_multiple_of(8) {
                at + 15
            } else {
                at - 1
            };
        }
        out
    }

    /// The bytes a frame needs to hold every bit.
    pub fn bytes(&self) -> usize {
        self.positions()
            .iter()
            .max()
            .map_or(0, |p| *p as usize / 8 + 1)
    }

    /// Whether every bit is inside `len` bytes.
    pub fn fits(&self, len: usize) -> bool {
        self.size > 0
            && self.size <= 64
            && self.positions().iter().all(|p| (*p as usize) < len * 8)
            && (!self.float || self.size == 32 || self.size == 64)
    }

    /// The raw bits, as an unsigned number.
    pub fn bits(&self, data: &[u8]) -> Option<u64> {
        let mut raw = 0u64;
        for (i, at) in self.positions().into_iter().enumerate() {
            let byte = *data.get((at / 8) as usize)?;
            let bit = u64::from((byte >> (at % 8)) & 1);
            if self.big_endian {
                raw = (raw << 1) | bit;
            } else {
                raw |= bit << i;
            }
        }
        Some(raw)
    }

    /// Puts `raw` into the signal's bits of `data`, leaving the others.
    pub fn put(&self, data: &mut [u8], raw: u64) {
        let n = self.size as usize;
        for (i, at) in self.positions().into_iter().enumerate() {
            let bit = if self.big_endian {
                (raw >> (n - 1 - i)) & 1
            } else {
                (raw >> i) & 1
            };
            let byte = &mut data[(at / 8) as usize];
            let mask = 1u8 << (at % 8);
            if bit == 1 {
                *byte |= mask;
            } else {
                *byte &= !mask;
            }
        }
    }

    /// The raw value as a number: sign extended, or the float the bits hold.
    pub fn raw(&self, bits: u64) -> f64 {
        if self.float {
            return if self.size == 32 {
                f64::from(f32::from_bits(bits as u32))
            } else {
                f64::from_bits(bits)
            };
        }
        self.integer(bits) as f64
    }

    /// The raw value as an integer, sign extended when signed.
    pub fn integer(&self, bits: u64) -> i128 {
        if self.signed && self.size < 128 && bits >> (self.size - 1) & 1 == 1 {
            i128::from(bits) - (1i128 << self.size)
        } else {
            i128::from(bits)
        }
    }

    /// Whether the physical value is a whole number whatever the raw one.
    fn integral(&self) -> bool {
        !self.float && self.factor.fract() == 0.0 && self.offset.fract() == 0.0
    }

    /// The physical value of `bits`.
    pub fn physical(&self, bits: u64) -> f64 {
        self.raw(bits) * self.factor + self.offset
    }

    /// The bits for physical value `value`, or why it does not fit.
    pub fn encode(&self, value: f64) -> Result<u64, String> {
        if !value.is_finite() {
            return Err(format!("{value} is not a number"));
        }
        let raw = (value - self.offset) / self.factor;
        if self.float {
            return Ok(if self.size == 32 {
                u64::from(crate::datatype::float32(raw)?.to_bits())
            } else {
                raw.to_bits()
            });
        }
        let rounded = raw.round();
        if (raw - rounded).abs() > 1e-6 * raw.abs().max(1.0) {
            return Err(format!(
                "{value} is not a step of {} from {}",
                self.factor, self.offset
            ));
        }
        let (lo, hi) = if self.signed {
            (
                -(2f64.powi(self.size as i32 - 1)),
                2f64.powi(self.size as i32 - 1) - 1.0,
            )
        } else {
            (0.0, 2f64.powi(self.size as i32) - 1.0)
        };
        if rounded < lo || rounded > hi {
            return Err(format!(
                "{value} does not fit {} bits (from {} to {})",
                self.size,
                lo * self.factor + self.offset,
                hi * self.factor + self.offset
            ));
        }
        let raw = rounded as i128;
        let mask = if self.size == 64 {
            u64::MAX
        } else {
            (1u64 << self.size) - 1
        };
        Ok((raw as u64) & mask)
    }
}

impl Signal {
    /// The kind of value the signal is on the router: text when its raw
    /// values are named, a bool for one plain bit, a whole number when the
    /// factor and offset keep it one, else a number.
    pub fn kind(&self) -> Kind {
        let l = &self.layout;
        if !self.values.is_empty() {
            Kind::String(0)
        } else if l.size == 1 && l.factor == 1.0 && l.offset == 0.0 && !l.signed {
            Kind::Bool
        } else if l.integral() {
            Kind::Int64
        } else {
            Kind::Float64
        }
    }

    /// The value of the signal in `data`, if the frame holds it.
    pub fn decode(&self, data: &[u8]) -> Option<Value> {
        let bits = self.layout.bits(data)?;
        if !self.values.is_empty() {
            let raw = self.layout.integer(bits);
            return Some(Value::String(
                self.values
                    .iter()
                    .find(|(id, _)| *id == raw)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| raw.to_string()),
            ));
        }
        let value = self.layout.physical(bits);
        Some(match self.kind() {
            Kind::Bool => Value::Bool(bits == 1),
            Kind::Int64 => Value::Int(value as i64),
            _ => Value::Float(tidy(value)),
        })
    }

    /// The bits for `value`: a named value or a number, true or false for
    /// a bit; or why it cannot be sent.
    pub fn encode(&self, value: &Value) -> Result<u64, String> {
        let number = match value {
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Int(i) => *i as f64,
            Value::Float(f) => *f,
            Value::String(text) => {
                let text = text.trim();
                if let Some((raw, _)) = self
                    .values
                    .iter()
                    .find(|(_, name)| name.eq_ignore_ascii_case(text))
                {
                    let mask = if self.layout.size == 64 {
                        u64::MAX
                    } else {
                        (1u64 << self.layout.size) - 1
                    };
                    return Ok((*raw as u64) & mask);
                }
                match text.parse::<f64>() {
                    Ok(n) if self.values.is_empty() => n,
                    Ok(n) => return self.raw_named(n),
                    Err(_) if self.values.is_empty() => {
                        return Err(format!("{text:?} is not a number"))
                    }
                    Err(_) => {
                        let names: Vec<&str> =
                            self.values.iter().map(|(_, n)| n.as_str()).collect();
                        return Err(format!("{text:?} is not one of {}", names.join(", ")));
                    }
                }
            }
            other => return Err(format!("a signal takes a number, not {other:?}")),
        };
        if !self.values.is_empty() {
            return self.raw_named(number);
        }
        if let Some([lo, hi]) = self.range {
            if number < lo || number > hi {
                return Err(format!(
                    "{number} is outside the signal's range, {lo} to {hi}"
                ));
            }
        }
        self.layout.encode(number)
    }

    /// A raw value given as a number for a signal whose values are named.
    fn raw_named(&self, raw: f64) -> Result<u64, String> {
        let plain = Layout {
            factor: 1.0,
            offset: 0.0,
            float: false,
            ..self.layout.clone()
        };
        plain.encode(raw)
    }
}

/// A computed value without the binary noise of the factor
/// (0.30000000000000004 as 0.3).
fn tidy(x: f64) -> f64 {
    let rounded = (x * 1e9).round() / 1e9;
    if (rounded - x).abs() < 1e-9 * x.abs().max(1.0) {
        rounded
    } else {
        x
    }
}
