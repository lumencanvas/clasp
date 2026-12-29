//! Data types of points, and how their bytes are laid out on the device.
//!
//! A protocol driver reads raw bytes in the order the device sends them
//! (for Modbus, each register high byte first). [`Order`] says how the
//! device arranges a value across those bytes, and [`Kind::decode`] turns
//! them into a CLASP value; [`Kind::encode`] is the way back, for writes.

use clasp_core::Value;

/// What a point holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Int8,
    Uint8,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Float32,
    Float64,
    /// Four decimal digits, one per nibble of a 16-bit word.
    Bcd16,
    /// Eight decimal digits across two words.
    Bcd32,
    /// Text of this many bytes, ended early by a zero byte. 0 when no
    /// length was given: a typed protocol's text, as long as it is.
    String(u16),
}

impl Kind {
    /// The kind a type name names. Besides the plain names, the IEC 61131
    /// ones PLC tools export are taken: `sint` (8 bits), `usint`, `byte`,
    /// `int` (16 bits), `uint`, `dint`, `udint`, `lint`, `ulint`, `word`,
    /// `dword`, `lword`, `real`, `lreal`.
    /// A string takes `length`, in bytes, which register devices need.
    pub fn parse(name: &str, length: Option<u16>) -> Result<Kind, String> {
        let kind = match name.trim().to_ascii_lowercase().as_str() {
            "bool" | "boolean" | "bit" => Kind::Bool,
            "int8" | "i8" | "sint" => Kind::Int8,
            "uint8" | "u8" | "usint" | "byte" => Kind::Uint8,
            "int16" | "i16" | "int" | "short" => Kind::Int16,
            "uint16" | "u16" | "uint" | "word" | "ushort" => Kind::Uint16,
            "int32" | "i32" | "dint" | "long" => Kind::Int32,
            "uint32" | "u32" | "udint" | "dword" | "ulong" => Kind::Uint32,
            "int64" | "i64" | "lint" => Kind::Int64,
            "uint64" | "u64" | "ulint" | "lword" => Kind::Uint64,
            "float32" | "f32" | "float" | "real" => Kind::Float32,
            "float64" | "f64" | "double" | "lreal" => Kind::Float64,
            "bcd16" | "bcd" => Kind::Bcd16,
            "bcd32" => Kind::Bcd32,
            "string" | "str" | "text" => Kind::String(length.unwrap_or(0)),
            other => return Err(format!("{other:?} is not a type this gateway reads")),
        };
        Ok(kind)
    }

    /// Its name, as written in a config.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Int8 => "int8",
            Kind::Uint8 => "uint8",
            Kind::Int16 => "int16",
            Kind::Uint16 => "uint16",
            Kind::Int32 => "int32",
            Kind::Uint32 => "uint32",
            Kind::Int64 => "int64",
            Kind::Uint64 => "uint64",
            Kind::Float32 => "float32",
            Kind::Float64 => "float64",
            Kind::Bcd16 => "bcd16",
            Kind::Bcd32 => "bcd32",
            Kind::String(_) => "string",
        }
    }

    /// How many bytes it takes; a bool takes one bit, counted here as 1.
    pub fn bytes(&self) -> u32 {
        match self {
            Kind::Bool | Kind::Int8 | Kind::Uint8 => 1,
            Kind::Int16 | Kind::Uint16 | Kind::Bcd16 => 2,
            Kind::Int32 | Kind::Uint32 | Kind::Float32 | Kind::Bcd32 => 4,
            Kind::Int64 | Kind::Uint64 | Kind::Float64 => 8,
            Kind::String(n) => u32::from(*n),
        }
    }

    pub fn is_numeric(&self) -> bool {
        !matches!(self, Kind::Bool | Kind::String(_))
    }

    /// The CLASP data type it is announced as.
    pub fn announced(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Float32 | Kind::Float64 => "f64",
            Kind::String(_) => "string",
            _ => "i64",
        }
    }

    /// The value in `raw`, laid out as `order` says. `raw` is exactly
    /// [`bytes`](Self::bytes) long (for a string, at least that long, padded
    /// to whole words). Returns why when the bytes are not a value: BCD
    /// with a nibble over 9, a float that is not a number.
    pub fn decode(&self, raw: &[u8], order: Order) -> Result<Value, String> {
        let bytes = self.order(order).to_big_endian(raw);
        let b = bytes.as_slice();
        let value = match self {
            Kind::Bool => Value::Bool(b.iter().any(|x| *x != 0)),
            Kind::Int8 => Value::Int(i8::from_be_bytes(take(b)) as i64),
            Kind::Uint8 => Value::Int(i64::from(b.first().copied().unwrap_or(0))),
            Kind::Int16 => Value::Int(i16::from_be_bytes(take(b)) as i64),
            Kind::Uint16 => Value::Int(u16::from_be_bytes(take(b)) as i64),
            Kind::Int32 => Value::Int(i32::from_be_bytes(take(b)) as i64),
            Kind::Uint32 => Value::Int(u32::from_be_bytes(take(b)) as i64),
            Kind::Int64 => Value::Int(i64::from_be_bytes(take(b))),
            Kind::Uint64 => {
                let n = u64::from_be_bytes(take(b));
                match i64::try_from(n) {
                    Ok(n) => Value::Int(n),
                    Err(_) => Value::Float(n as f64),
                }
            }
            Kind::Float32 => float(widen(f32::from_be_bytes(take(b))))?,
            Kind::Float64 => float(f64::from_be_bytes(take(b)))?,
            Kind::Bcd16 => Value::Int(bcd(&b[..2])?),
            Kind::Bcd32 => Value::Int(bcd(&b[..4])?),
            Kind::String(n) => {
                let text = &b[..usize::from(*n).min(b.len())];
                let end = text.iter().position(|x| *x == 0).unwrap_or(text.len());
                Value::String(String::from_utf8_lossy(&text[..end]).trim_end().to_string())
            }
        };
        Ok(value)
    }

    /// The bytes of `value` laid out as `order` says, `bytes` long (a
    /// string is padded with zeros to whole words). Refuses a value of the
    /// wrong type or out of the type's range, saying why.
    pub fn encode(&self, value: &Value, order: Order) -> Result<Vec<u8>, String> {
        let big: Vec<u8> = match self {
            Kind::Bool => vec![u8::from(truthy(value)?)],
            Kind::Int8 => vec![int(value, i8::MIN as i128, i8::MAX as i128)? as i8 as u8],
            Kind::Uint8 => vec![int(value, 0, u8::MAX as i128)? as u8],
            Kind::Int16 => (int(value, i16::MIN as i128, i16::MAX as i128)? as i16)
                .to_be_bytes()
                .to_vec(),
            Kind::Uint16 => (int(value, 0, u16::MAX as i128)? as u16)
                .to_be_bytes()
                .to_vec(),
            Kind::Int32 => (int(value, i32::MIN as i128, i32::MAX as i128)? as i32)
                .to_be_bytes()
                .to_vec(),
            Kind::Uint32 => (int(value, 0, u32::MAX as i128)? as u32)
                .to_be_bytes()
                .to_vec(),
            Kind::Int64 => (int(value, i64::MIN as i128, i64::MAX as i128)? as i64)
                .to_be_bytes()
                .to_vec(),
            Kind::Uint64 => (int(value, 0, u64::MAX as i128)? as u64)
                .to_be_bytes()
                .to_vec(),
            Kind::Float32 => float32(number(value)?)?.to_be_bytes().to_vec(),
            Kind::Float64 => number(value)?.to_be_bytes().to_vec(),
            Kind::Bcd16 => to_bcd(int(value, 0, 9_999)? as u32, 2),
            Kind::Bcd32 => to_bcd(int(value, 0, 99_999_999)? as u32, 4),
            Kind::String(n) => {
                let Value::String(text) = value else {
                    return Err("expects text".into());
                };
                let n = usize::from(*n);
                if text.len() > n {
                    return Err(format!("takes at most {n} bytes of text"));
                }
                let mut bytes = text.as_bytes().to_vec();
                bytes.resize(n + n % 2, 0);
                bytes
            }
        };
        Ok(self.order(order).from_big_endian(&big))
    }

    /// Text is only ever byte swapped, never word reordered.
    fn order(&self, order: Order) -> Order {
        match self {
            Kind::String(_) => Order {
                swap_words: false,
                swap_bytes: order.swap_bytes,
            },
            _ => order,
        }
    }
}

/// How a device lays a value across its 16-bit words, in the letters
/// gateway tools use for the four bytes of a 32-bit value: `ABCD` is big
/// endian (the Modbus default), `CDAB` swaps the words, `BADC` swaps the
/// bytes in each word and `DCBA` is little endian. For 64-bit values a word
/// swap reverses all four words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    pub swap_words: bool,
    pub swap_bytes: bool,
}

impl Order {
    pub const BIG_ENDIAN: Order = Order {
        swap_words: false,
        swap_bytes: false,
    };

    pub fn parse(text: &str) -> Result<Order, String> {
        let (swap_words, swap_bytes) = match text.trim().to_ascii_uppercase().as_str() {
            "ABCD" | "BIG" | "BE" | "ABCDEFGH" => (false, false),
            "CDAB" | "WORDSWAP" | "GHEFCDAB" => (true, false),
            "BADC" | "BYTESWAP" | "BADCFEHG" => (false, true),
            "DCBA" | "LITTLE" | "LE" | "HGFEDCBA" => (true, true),
            _ => {
                return Err(format!(
                    "order {text:?} is not one of ABCD, CDAB, BADC or DCBA"
                ))
            }
        };
        Ok(Order {
            swap_words,
            swap_bytes,
        })
    }

    pub fn name(&self) -> &'static str {
        match (self.swap_words, self.swap_bytes) {
            (false, false) => "ABCD",
            (true, false) => "CDAB",
            (false, true) => "BADC",
            (true, true) => "DCBA",
        }
    }

    /// The device's bytes rearranged big endian.
    pub fn to_big_endian(&self, raw: &[u8]) -> Vec<u8> {
        let mut bytes = raw.to_vec();
        if self.swap_bytes {
            for pair in bytes.as_chunks_mut::<2>().0 {
                pair.swap(0, 1);
            }
        }
        if self.swap_words && bytes.len() > 2 {
            let (words, tail) = bytes.as_chunks::<2>();
            let mut out: Vec<u8> = words.iter().rev().flatten().copied().collect();
            out.extend_from_slice(tail);
            bytes = out;
        }
        bytes
    }

    /// Big-endian bytes rearranged as the device lays them out. Both swaps
    /// undo themselves, so this is the same rearrangement.
    pub fn from_big_endian(&self, big: &[u8]) -> Vec<u8> {
        self.to_big_endian(big)
    }
}

fn take<const N: usize>(b: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    let n = N.min(b.len());
    out[..n].copy_from_slice(&b[..n]);
    out
}

/// A float32 as the f64 with the shortest decimal that reads back as it,
/// so 22.1 stays 22.1 rather than 22.100000381469727.
pub fn widen(f: f32) -> f64 {
    if !f.is_finite() {
        return f64::from(f);
    }
    f.to_string().parse().unwrap_or(f64::from(f))
}

fn float(f: f64) -> Result<Value, String> {
    if f.is_finite() {
        Ok(Value::Float(f))
    } else {
        Err("not a number".into())
    }
}

fn bcd(b: &[u8]) -> Result<i64, String> {
    let mut n: i64 = 0;
    for byte in b {
        for nibble in [byte >> 4, byte & 0x0f] {
            if nibble > 9 {
                return Err("not BCD".into());
            }
            n = n * 10 + i64::from(nibble);
        }
    }
    Ok(n)
}

fn to_bcd(mut n: u32, bytes: usize) -> Vec<u8> {
    let mut out = vec![0u8; bytes];
    for byte in out.iter_mut().rev() {
        let low = (n % 10) as u8;
        n /= 10;
        let high = (n % 10) as u8;
        n /= 10;
        *byte = (high << 4) | low;
    }
    out
}

/// `n` as a float32, or why not: past the largest float32 it would be
/// written as infinity, and NaN or infinity is never meant.
pub(crate) fn float32(n: f64) -> Result<f32, String> {
    if !n.is_finite() || n.abs() > f64::from(f32::MAX) {
        return Err(format!(
            "expects a number from {} to {}",
            f32::MIN,
            f32::MAX
        ));
    }
    Ok(n as f32)
}

pub(crate) fn truthy(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Int(n) => Ok(*n != 0),
        // NaN is not true: it would switch an output on.
        Value::Float(f) if f.is_finite() => Ok(*f != 0.0),
        _ => Err("expects true or false".into()),
    }
}

pub(crate) fn number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Int(n) => Ok(*n as f64),
        Value::Float(f) if f.is_finite() => Ok(*f),
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        _ => Err("expects a number".into()),
    }
}

/// A whole number in `min..=max`. A float is rounded to the nearest.
pub(crate) fn int(value: &Value, min: i128, max: i128) -> Result<i128, String> {
    let n = match value {
        Value::Int(n) => i128::from(*n),
        Value::Bool(b) => i128::from(*b),
        Value::Float(f) if f.is_finite() => f.round() as i128,
        _ => return Err("expects a number".into()),
    };
    if n < min || n > max {
        return Err(format!("expects a number from {min} to {max}"));
    }
    Ok(n)
}

#[cfg(test)]
#[path = "datatype_tests.rs"]
mod tests;
