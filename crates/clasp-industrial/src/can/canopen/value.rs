//! CANopen's data types (CiA 301 section 7.1) and values of them: little
//! endian, integers of 8 to 64 bits, reals, and strings.

use clasp_core::Value;

use crate::datatype::Kind;

/// A data type of the object dictionary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    Bool,
    /// A signed integer of this many bits.
    Int(u8),
    /// An unsigned integer of this many bits.
    Uint(u8),
    Real32,
    Real64,
    /// VISIBLE_STRING.
    Text,
    /// OCTET_STRING, DOMAIN and the like: bytes, shown as hex.
    Bytes,
}

impl DataType {
    /// The type a CiA 301 data type code (an EDS file's `DataType`) names.
    pub fn from_code(code: u16) -> Option<DataType> {
        Some(match code {
            0x0001 => DataType::Bool,
            0x0002 => DataType::Int(8),
            0x0003 => DataType::Int(16),
            0x0004 => DataType::Int(32),
            0x0005 => DataType::Uint(8),
            0x0006 => DataType::Uint(16),
            0x0007 => DataType::Uint(32),
            0x0008 => DataType::Real32,
            0x0009 => DataType::Text,
            0x000A | 0x000F => DataType::Bytes,
            0x0010 => DataType::Int(24),
            0x0011 => DataType::Real64,
            0x0012 => DataType::Int(40),
            0x0013 => DataType::Int(48),
            0x0014 => DataType::Int(56),
            0x0015 => DataType::Int(64),
            0x0016 => DataType::Uint(24),
            0x0018 => DataType::Uint(40),
            0x0019 => DataType::Uint(48),
            0x001A => DataType::Uint(56),
            0x001B => DataType::Uint(64),
            _ => return None,
        })
    }

    /// The type a point's kind asks for.
    pub fn from_kind(kind: Kind) -> Option<DataType> {
        Some(match kind {
            Kind::Bool => DataType::Bool,
            Kind::Int8 => DataType::Int(8),
            Kind::Uint8 => DataType::Uint(8),
            Kind::Int16 => DataType::Int(16),
            Kind::Uint16 => DataType::Uint(16),
            Kind::Int32 => DataType::Int(32),
            Kind::Uint32 => DataType::Uint(32),
            Kind::Int64 => DataType::Int(64),
            Kind::Uint64 => DataType::Uint(64),
            Kind::Float32 => DataType::Real32,
            Kind::Float64 => DataType::Real64,
            Kind::String(_) => DataType::Text,
            Kind::Bcd16 | Kind::Bcd32 => return None,
        })
    }

    /// The kind of a point of this type, for its announcement.
    pub fn kind(self) -> Option<Kind> {
        Some(match self {
            DataType::Bool => Kind::Bool,
            DataType::Int(b) if b <= 8 => Kind::Int8,
            DataType::Int(b) if b <= 16 => Kind::Int16,
            DataType::Int(b) if b <= 32 => Kind::Int32,
            DataType::Int(_) => Kind::Int64,
            DataType::Uint(b) if b <= 8 => Kind::Uint8,
            DataType::Uint(b) if b <= 16 => Kind::Uint16,
            DataType::Uint(b) if b <= 32 => Kind::Uint32,
            DataType::Uint(_) => Kind::Uint64,
            DataType::Real32 => Kind::Float32,
            DataType::Real64 => Kind::Float64,
            DataType::Text => Kind::String(0),
            DataType::Bytes => return None,
        })
    }

    /// The size of a value of this type, in bytes; none for a string.
    pub fn size(self) -> Option<usize> {
        match self {
            DataType::Bool => Some(1),
            DataType::Int(b) | DataType::Uint(b) => Some(usize::from(b).div_ceil(8)),
            DataType::Real32 => Some(4),
            DataType::Real64 => Some(8),
            DataType::Text | DataType::Bytes => None,
        }
    }

    /// The type of a value whose type nothing says, by its size: an
    /// unsigned integer of up to 8 bytes, else bytes.
    pub fn by_size(bytes: usize) -> DataType {
        match bytes {
            1..=8 => DataType::Uint((bytes * 8) as u8),
            _ => DataType::Bytes,
        }
    }

    /// The type of a PDO-mapped value whose type nothing says, by its
    /// length in bits.
    pub fn by_bits(bits: u8) -> DataType {
        match bits {
            1 => DataType::Bool,
            b if b <= 64 => DataType::Uint(b),
            _ => DataType::Bytes,
        }
    }

    pub fn name(self) -> String {
        match self {
            DataType::Bool => "BOOLEAN".into(),
            DataType::Int(b) => format!("INTEGER{b}"),
            DataType::Uint(b) => format!("UNSIGNED{b}"),
            DataType::Real32 => "REAL32".into(),
            DataType::Real64 => "REAL64".into(),
            DataType::Text => "VISIBLE_STRING".into(),
            DataType::Bytes => "OCTET_STRING".into(),
        }
    }
}

/// A value of type `ty` from its bytes.
pub fn decode(bytes: &[u8], ty: DataType) -> Result<Value, String> {
    if let Some(size) = ty.size() {
        if bytes.len() < size {
            return Err(format!(
                "the node sent {} bytes for a {} of {size}",
                bytes.len(),
                ty.name()
            ));
        }
    }
    let mut word = [0u8; 8];
    let n = bytes.len().min(8);
    word[..n].copy_from_slice(&bytes[..n]);
    let raw = u64::from_le_bytes(word);
    Ok(match ty {
        DataType::Bool => Value::Bool(raw & 0xFF != 0),
        DataType::Int(b) => {
            let shift = 64 - u32::from(b);
            Value::Int(((raw << shift) as i64) >> shift)
        }
        DataType::Uint(b) => {
            let v = if b >= 64 {
                raw
            } else {
                raw & ((1u64 << b) - 1)
            };
            i64::try_from(v).map_or(Value::Float(v as f64), Value::Int)
        }
        DataType::Real32 => Value::Float(f64::from(f32::from_bits(raw as u32))),
        DataType::Real64 => Value::Float(f64::from_bits(raw)),
        DataType::Text => {
            let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            Value::String(String::from_utf8_lossy(&bytes[..end]).into_owned())
        }
        DataType::Bytes => Value::String(bytes.iter().map(|b| format!("{b:02X}")).collect()),
    })
}

/// The bytes of `value` as type `ty`, for a download.
pub fn encode(value: &Value, ty: DataType) -> Result<Vec<u8>, String> {
    let whole = |v: &Value| -> Result<i128, String> {
        match v {
            Value::Bool(b) => Ok(i128::from(*b)),
            Value::Int(i) => Ok(i128::from(*i)),
            Value::Float(f) if f.fract() == 0.0 && f.is_finite() => Ok(*f as i128),
            other => Err(format!("{other:?} is not a whole number")),
        }
    };
    let number = |v: &Value| -> Result<f64, String> {
        match v {
            Value::Bool(b) => Ok(f64::from(u8::from(*b))),
            _ => v.as_f64().ok_or_else(|| format!("{v:?} is not a number")),
        }
    };
    Ok(match ty {
        DataType::Bool => vec![u8::from(whole(value)? != 0)],
        DataType::Int(b) | DataType::Uint(b) => {
            let v = whole(value)?;
            let (lo, hi) = if matches!(ty, DataType::Int(_)) {
                (-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1)
            } else {
                (0, (1i128 << b) - 1)
            };
            if v < lo || v > hi {
                return Err(format!("{v} does not fit a {}", ty.name()));
            }
            let size = usize::from(b).div_ceil(8);
            (v as u64).to_le_bytes()[..size].to_vec()
        }
        DataType::Real32 => crate::datatype::float32(number(value)?)?
            .to_le_bytes()
            .to_vec(),
        DataType::Real64 => number(value)?.to_le_bytes().to_vec(),
        DataType::Text => match value {
            Value::String(s) => s.as_bytes().to_vec(),
            other => return Err(format!("{other:?} is not text")),
        },
        DataType::Bytes => match value {
            Value::Bytes(b) => b.clone(),
            Value::String(s) => hex(s).ok_or_else(|| format!("{s:?} is not hex bytes"))?,
            other => return Err(format!("{other:?} is not bytes")),
        },
    })
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok())
        .collect()
}
