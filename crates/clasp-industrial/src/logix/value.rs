//! Logix values to CLASP values and back.

use clasp_core::Value;
use enip::{Type, STRING_HANDLE, STRING_SIZE};

use crate::datatype::{int, number, truthy, widen, Kind};
use crate::driver::Reading;

/// What a tag held, for a point of `kind` (if its config names one). A
/// STRING, or any structure of a point typed `string`, is its text; any
/// other structure is not a point's value.
pub(super) fn reading(value: &enip::Value, kind: Option<Kind>) -> Reading {
    use enip::Value as V;
    Reading::Good(match *value {
        V::Bool(b) => Value::Bool(b),
        V::Sint(n) => Value::Int(n.into()),
        V::Int(n) => Value::Int(n.into()),
        V::Dint(n) => Value::Int(n.into()),
        V::Lint(n) => Value::Int(n),
        V::Usint(n) | V::Byte(n) => Value::Int(n.into()),
        V::Uint(n) | V::Word(n) => Value::Int(n.into()),
        V::Udint(n) | V::Dword(n) => Value::Int(n.into()),
        V::Ulint(n) | V::Lword(n) => match i64::try_from(n) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Float(n as f64),
        },
        V::Real(f) => Value::Float(widen(f)),
        V::Lreal(f) => Value::Float(f),
        V::Struct { handle, .. } => {
            let stringy = handle == STRING_HANDLE || matches!(kind, Some(Kind::String(_)));
            return match (stringy, value.as_string()) {
                (true, Some(text)) => Reading::Good(Value::String(text)),
                (true, None) => Reading::Bad(
                    "the tag is not a string: its length is past its characters".into(),
                ),
                (false, _) => Reading::Bad(
                    "the tag is a structure: name one of its members, as Tag.Member".into(),
                ),
            };
        }
    })
}

/// The type a point of `kind` writes when the tag has not been read.
pub(super) fn type_for(kind: Kind) -> Option<Type> {
    Some(match kind {
        Kind::Bool => Type::Bool,
        Kind::Int8 => Type::Sint,
        Kind::Uint8 => Type::Usint,
        Kind::Int16 => Type::Int,
        Kind::Uint16 => Type::Uint,
        Kind::Int32 => Type::Dint,
        Kind::Uint32 => Type::Udint,
        Kind::Int64 => Type::Lint,
        Kind::Uint64 => Type::Ulint,
        Kind::Float32 => Type::Real,
        Kind::Float64 => Type::Lreal,
        Kind::String(_) => Type::Struct(STRING_HANDLE),
        Kind::Bcd16 | Kind::Bcd32 => return None,
    })
}

/// The Logix value to write for `raw` to a tag of type `ty` whose
/// structure (for a string) is `size` bytes. Refuses a value the type
/// does not hold, saying why.
pub(super) fn to_value(raw: &Value, ty: Type, size: usize) -> Result<enip::Value, String> {
    use enip::Value as V;
    let whole = |min: i128, max: i128| int(raw, min, max);
    Ok(match ty {
        Type::Bool => V::Bool(truthy(raw)?),
        Type::Sint => V::Sint(whole(i8::MIN.into(), i8::MAX.into())? as i8),
        Type::Int => V::Int(whole(i16::MIN.into(), i16::MAX.into())? as i16),
        Type::Dint => V::Dint(whole(i32::MIN.into(), i32::MAX.into())? as i32),
        Type::Lint => V::Lint(whole(i64::MIN.into(), i64::MAX.into())? as i64),
        Type::Usint => V::Usint(whole(0, u8::MAX.into())? as u8),
        Type::Byte => V::Byte(whole(0, u8::MAX.into())? as u8),
        Type::Uint => V::Uint(whole(0, u16::MAX.into())? as u16),
        Type::Word => V::Word(whole(0, u16::MAX.into())? as u16),
        Type::Udint => V::Udint(whole(0, u32::MAX.into())? as u32),
        Type::Dword => V::Dword(whole(0, u32::MAX.into())? as u32),
        Type::Ulint => V::Ulint(whole(0, u64::MAX.into())? as u64),
        Type::Lword => V::Lword(whole(0, u64::MAX.into())? as u64),
        Type::Real => {
            let n = number(raw)?;
            if n.abs() > f64::from(f32::MAX) {
                return Err("expects a number a REAL holds".into());
            }
            V::Real(n as f32)
        }
        Type::Lreal => V::Lreal(number(raw)?),
        Type::Struct(handle) => match raw {
            Value::String(text) => {
                let size = if size == 0 { STRING_SIZE } else { size };
                enip::Value::string(handle, size, text)?
            }
            _ => return Err("expects text".into()),
        },
        Type::Other(code) => {
            return Err(format!(
                "writes of a tag of type 0x{code:04X} are not supported"
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logix_values_become_clasp_values() {
        let good = |v: &enip::Value| reading(v, None);
        assert_eq!(good(&enip::Value::Dint(-7)), Reading::Good(Value::Int(-7)));
        assert_eq!(
            good(&enip::Value::Real(1.5)),
            Reading::Good(Value::Float(1.5))
        );
        assert_eq!(
            good(&enip::Value::Ulint(u64::MAX)),
            Reading::Good(Value::Float(u64::MAX as f64))
        );
        let text = enip::Value::string(STRING_HANDLE, STRING_SIZE, "Line 1").unwrap();
        assert_eq!(good(&text), Reading::Good(Value::String("Line 1".into())));
        // A string type of its own is text when the point says so.
        let short = enip::Value::string(0x1234, 24, "abc").unwrap();
        assert!(matches!(good(&short), Reading::Bad(why) if why.contains("Tag.Member")));
        assert_eq!(
            reading(&short, Some(Kind::String(0))),
            Reading::Good(Value::String("abc".into()))
        );
    }

    #[test]
    fn a_write_takes_the_tag_type_and_its_range() {
        assert_eq!(
            to_value(&Value::Float(24.4), Type::Int, 0),
            Ok(enip::Value::Int(24))
        );
        assert!(to_value(&Value::Int(70_000), Type::Int, 0)
            .unwrap_err()
            .contains("-32768 to 32767"));
        assert_eq!(
            to_value(&Value::Int(1), Type::Bool, 0),
            Ok(enip::Value::Bool(true))
        );
        assert!(to_value(&Value::Float(1e39), Type::Real, 0).is_err());
        let text = to_value(
            &Value::String("Line 2".into()),
            Type::Struct(STRING_HANDLE),
            0,
        )
        .unwrap();
        assert_eq!(text.as_string().as_deref(), Some("Line 2"));
        assert!(to_value(&Value::Int(1), Type::Struct(STRING_HANDLE), 88).is_err());
        assert!(to_value(&Value::String("x".repeat(30)), Type::Struct(1), 24).is_err());
        assert_eq!(type_for(Kind::Uint16), Some(Type::Uint));
        assert_eq!(type_for(Kind::Bcd16), None);
    }
}
