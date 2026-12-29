//! TwinCAT values to CLASP values and back. TwinCAT keeps numbers little
//! endian, a STRING as Windows-1252 text ended by a zero byte, and a
//! WSTRING as UTF-16.

use clasp_core::Value;

use crate::datatype::{Kind, Order};
use crate::driver::Reading;

/// The ADS base types (ADST_*) a symbol's information names.
pub(super) mod adst {
    pub const VOID: u32 = 0;
    pub const INT16: u32 = 2;
    pub const INT32: u32 = 3;
    pub const REAL32: u32 = 4;
    pub const REAL64: u32 = 5;
    pub const INT8: u32 = 16;
    pub const UINT8: u32 = 17;
    pub const UINT16: u32 = 18;
    pub const UINT32: u32 = 19;
    pub const INT64: u32 = 20;
    pub const UINT64: u32 = 21;
    pub const STRING: u32 = 30;
    pub const WSTRING: u32 = 31;
    pub const REAL80: u32 = 32;
    pub const BIT: u32 = 33;
    pub const BIGTYPE: u32 = 65;
}

/// How a point's bytes are a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    One(Kind),
    /// An array of `count` values of a kind.
    Many(Kind, usize),
    /// A STRING of this many bytes, its ending zero among them.
    Text(usize),
    /// A WSTRING of this many bytes.
    WideText(usize),
}

impl Shape {
    /// How many bytes it takes.
    pub fn size(&self) -> usize {
        match *self {
            Shape::One(kind) => kind.bytes() as usize,
            Shape::Many(kind, n) => kind.bytes() as usize * n,
            Shape::Text(n) | Shape::WideText(n) => n,
        }
    }
}

/// The kind of an ADS base type, for a number or a bool.
fn base_kind(base_type: u32) -> Option<Kind> {
    Some(match base_type {
        adst::BIT => Kind::Bool,
        adst::INT8 => Kind::Int8,
        adst::UINT8 => Kind::Uint8,
        adst::INT16 => Kind::Int16,
        adst::UINT16 => Kind::Uint16,
        adst::INT32 => Kind::Int32,
        adst::UINT32 => Kind::Uint32,
        adst::INT64 => Kind::Int64,
        adst::UINT64 => Kind::Uint64,
        adst::REAL32 => Kind::Float32,
        adst::REAL64 => Kind::Float64,
        _ => return None,
    })
}

/// The shape of a symbol the PLC says is a `type_name` of base type
/// `base_type`, `size` bytes, for a point of `kind` if its config names
/// one.
pub(super) fn shape(
    base_type: u32,
    type_name: &str,
    size: usize,
    kind: Option<Kind>,
) -> Result<Shape, String> {
    let type_name = type_name.trim();
    let wide = base_type == adst::WSTRING || type_name.to_ascii_uppercase().starts_with("WSTRING");
    match kind {
        Some(Kind::String(_)) if wide => return Ok(Shape::WideText(size)),
        Some(Kind::String(_)) => return Ok(Shape::Text(size)),
        Some(kind @ (Kind::Bcd16 | Kind::Bcd32)) => {
            return Err(format!("{} is for register devices", kind.name()))
        }
        Some(kind) if kind.bytes() as usize == size => return Ok(Shape::One(kind)),
        Some(kind) => {
            return Err(format!(
                "it is a {type_name} of {size} bytes, not a {} ({} bytes)",
                kind.name(),
                kind.bytes()
            ))
        }
        None => {}
    }
    match base_type {
        adst::STRING => return Ok(Shape::Text(size)),
        adst::WSTRING => return Ok(Shape::WideText(size)),
        adst::REAL80 => return Err(format!("{type_name} (an 80-bit float) is not read")),
        _ => {}
    }
    let Some(kind) = base_kind(base_type) else {
        return Err(if type_name.to_ascii_uppercase().starts_with("ARRAY") {
            format!("{type_name}: name one element, and one of its members, as Name[1].Member")
        } else if base_type == adst::BIGTYPE || base_type == adst::VOID {
            format!("it is a {type_name}: name one of its members, as Name.Member")
        } else {
            format!("its type {type_name} (base type {base_type}) is not read")
        });
    };
    let one = kind.bytes() as usize;
    if size == one {
        Ok(Shape::One(kind))
    } else if size > one && size.is_multiple_of(one) {
        Ok(Shape::Many(kind, size / one))
    } else {
        Err(format!(
            "it is a {type_name} of {size} bytes, which is not whole {}s",
            kind.name()
        ))
    }
}

/// One value of `kind` from its little-endian bytes.
fn one(kind: Kind, raw: &[u8]) -> Result<Value, String> {
    let n = kind.bytes() as usize;
    if raw.len() < n {
        return Err(format!("the PLC sent {} bytes of {n}", raw.len()));
    }
    let mut big = raw[..n].to_vec();
    big.reverse();
    kind.decode(&big, Order::BIG_ENDIAN)
}

/// What `raw`, as the PLC sent it, holds as a point of `shape`.
pub(super) fn reading(shape: Shape, raw: &[u8]) -> Reading {
    let value = match shape {
        Shape::One(kind) => one(kind, raw),
        Shape::Many(kind, count) => {
            let n = kind.bytes() as usize;
            if raw.len() < n * count {
                Err(format!("the PLC sent {} bytes of {}", raw.len(), n * count))
            } else {
                raw.chunks(n)
                    .take(count)
                    .map(|bytes| one(kind, bytes))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Value::Array)
            }
        }
        Shape::Text(_) => {
            let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
            Ok(Value::String(
                raw[..end].iter().map(|b| cp1252(*b)).collect(),
            ))
        }
        Shape::WideText(_) => {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .take_while(|u| *u != 0)
                .collect();
            Ok(Value::String(String::from_utf16_lossy(&units)))
        }
    };
    match value {
        Ok(value) => Reading::Good(value),
        Err(why) => Reading::Bad(why),
    }
}

/// The bytes to write for `raw` to a point of `shape`, or why not.
pub(super) fn encode(shape: Shape, raw: &Value) -> Result<Vec<u8>, String> {
    let one = |kind: Kind, value: &Value| -> Result<Vec<u8>, String> {
        let mut bytes = kind.encode(value, Order::BIG_ENDIAN)?;
        bytes.reverse();
        Ok(bytes)
    };
    match shape {
        Shape::One(kind) => one(kind, raw),
        Shape::Many(kind, count) => match raw {
            Value::Array(items) if items.len() == count => {
                let mut out = Vec::with_capacity(shape.size());
                for item in items {
                    out.extend(one(kind, item)?);
                }
                Ok(out)
            }
            _ => Err(format!(
                "it is an array of {count}: write a list of {count}, or one element"
            )),
        },
        Shape::Text(n) => {
            let Value::String(text) = raw else {
                return Err("expects text".into());
            };
            let mut bytes = text
                .chars()
                .map(|c| to_cp1252(c).ok_or_else(|| format!("{c:?} is not in a TwinCAT STRING")))
                .collect::<Result<Vec<u8>, _>>()?;
            if bytes.len() + 1 > n {
                return Err(format!("takes at most {} characters", n.saturating_sub(1)));
            }
            bytes.resize(n, 0);
            Ok(bytes)
        }
        Shape::WideText(n) => {
            let Value::String(text) = raw else {
                return Err("expects text".into());
            };
            let units: Vec<u16> = text.encode_utf16().collect();
            if (units.len() + 1) * 2 > n {
                return Err(format!(
                    "takes at most {} characters",
                    (n / 2).saturating_sub(1)
                ));
            }
            let mut bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
            bytes.resize(n, 0);
            Ok(bytes)
        }
    }
}

/// Windows-1252 from 0x80 to 0x9F; the rest of it is Latin-1. Bytes
/// it leaves unassigned read as themselves.
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{8D}', '\u{017D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{9D}', '\u{017E}', '\u{0178}',
];

fn cp1252(b: u8) -> char {
    match b {
        0x80..=0x9F => CP1252_HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

fn to_cp1252(c: char) -> Option<u8> {
    match u32::from(c) {
        n @ (0..=0x7F | 0xA0..=0xFF) => Some(n as u8),
        _ => CP1252_HIGH
            .iter()
            .position(|h| *h == c)
            .map(|i| 0x80 + i as u8),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_is_shaped_by_its_type() {
        assert_eq!(
            shape(adst::REAL32, "REAL", 4, None),
            Ok(Shape::One(Kind::Float32))
        );
        assert_eq!(
            shape(adst::BIT, "BOOL", 1, None),
            Ok(Shape::One(Kind::Bool))
        );
        assert_eq!(
            shape(adst::INT16, "ARRAY [0..9] OF INT", 20, None),
            Ok(Shape::Many(Kind::Int16, 10))
        );
        assert_eq!(
            shape(adst::STRING, "STRING(80)", 81, None),
            Ok(Shape::Text(81))
        );
        assert_eq!(
            shape(adst::WSTRING, "WSTRING(20)", 42, None),
            Ok(Shape::WideText(42))
        );
        // TIME and an enumeration are their whole numbers.
        assert_eq!(
            shape(adst::UINT32, "TIME", 4, None),
            Ok(Shape::One(Kind::Uint32))
        );
        assert_eq!(
            shape(adst::INT16, "E_Mode", 2, None),
            Ok(Shape::One(Kind::Int16))
        );
        // A type given reads the bytes as it, if it fits them.
        assert_eq!(
            shape(adst::UINT16, "WORD", 2, Some(Kind::Int16)),
            Ok(Shape::One(Kind::Int16))
        );
        assert_eq!(
            shape(adst::STRING, "STRING(10)", 11, Some(Kind::String(0))),
            Ok(Shape::Text(11))
        );
        for (base, name, size, kind, says) in [
            (
                adst::BIGTYPE,
                "ST_Motor",
                24,
                None,
                "name one of its members",
            ),
            (
                adst::BIGTYPE,
                "ARRAY [1..3] OF ST_Motor",
                72,
                None,
                "Name[1].Member",
            ),
            (adst::REAL80, "LREAL80", 10, None, "80-bit"),
            (adst::REAL32, "REAL", 4, Some(Kind::Int16), "not a int16"),
            (adst::INT16, "INT", 2, Some(Kind::Bcd16), "register devices"),
        ] {
            let e = shape(base, name, size, kind).unwrap_err();
            assert!(e.contains(says), "{name}: {e}");
        }
    }

    #[test]
    fn values_come_little_endian() {
        assert_eq!(
            reading(Shape::One(Kind::Float32), &21.5f32.to_le_bytes()),
            Reading::Good(Value::Float(21.5))
        );
        assert_eq!(
            reading(Shape::One(Kind::Int16), &(-300i16).to_le_bytes()),
            Reading::Good(Value::Int(-300))
        );
        assert_eq!(
            reading(Shape::One(Kind::Bool), &[1]),
            Reading::Good(Value::Bool(true))
        );
        assert_eq!(
            reading(Shape::Many(Kind::Uint16, 3), &[1, 0, 2, 0, 3, 1]),
            Reading::Good(Value::Array(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(259)
            ]))
        );
        assert!(matches!(
            reading(Shape::One(Kind::Int32), &[1, 2]),
            Reading::Bad(_)
        ));
        assert!(matches!(
            reading(Shape::One(Kind::Float64), &f64::NAN.to_le_bytes()),
            Reading::Bad(_)
        ));
    }

    #[test]
    fn text_is_windows_1252_or_utf16() {
        assert_eq!(
            reading(Shape::Text(11), b"Pr\xfcfung \x80\0junk"),
            Reading::Good(Value::String("Pr\u{fc}fung \u{20AC}".into()))
        );
        let wide: Vec<u8> = "Ventil \u{2192}"
            .encode_utf16()
            .chain([0, 0x41])
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(
            reading(Shape::WideText(20), &wide),
            Reading::Good(Value::String("Ventil \u{2192}".into()))
        );
    }

    #[test]
    fn writes_fit_the_type() {
        assert_eq!(
            encode(Shape::One(Kind::Int32), &Value::Int(-2)),
            Ok((-2i32).to_le_bytes().to_vec())
        );
        assert_eq!(
            encode(Shape::One(Kind::Float32), &Value::Float(21.5)),
            Ok(21.5f32.to_le_bytes().to_vec())
        );
        assert_eq!(
            encode(Shape::One(Kind::Bool), &Value::Bool(true)),
            Ok(vec![1])
        );
        assert!(encode(Shape::One(Kind::Uint8), &Value::Int(300)).is_err());
        assert_eq!(
            encode(
                Shape::Many(Kind::Int16, 2),
                &Value::Array(vec![Value::Int(1), Value::Int(-1)])
            ),
            Ok(vec![1, 0, 0xff, 0xff])
        );
        assert!(encode(Shape::Many(Kind::Int16, 2), &Value::Int(1)).is_err());
        assert_eq!(
            encode(Shape::Text(6), &Value::String("\u{20AC}5".into())),
            Ok(vec![0x80, b'5', 0, 0, 0, 0])
        );
        let e = encode(Shape::Text(4), &Value::String("abcd".into())).unwrap_err();
        assert!(e.contains("at most 3"), "{e}");
        assert!(encode(Shape::Text(9), &Value::String("\u{2192}".into())).is_err());
        assert_eq!(
            encode(Shape::WideText(6), &Value::String("\u{2192}".into())),
            Ok(vec![0x92, 0x21, 0, 0, 0, 0])
        );
        assert!(encode(Shape::WideText(4), &Value::String("ab".into())).is_err());
    }
}
