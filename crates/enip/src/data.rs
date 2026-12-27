//! Logix data types and the values tags hold.

use std::fmt;

/// The type code a reply gives for a structure; the structure's handle
/// follows it.
pub(crate) const STRUCT: u16 = 0x02A0;

/// The handle of Logix's own STRING type.
pub const STRING_HANDLE: u16 = 0x0FCE;
/// The bytes of a Logix STRING: its length as a DINT, then 82
/// characters, then two bytes of padding.
pub const STRING_SIZE: usize = 88;

/// A Logix data type, as a reply names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Bool,
    Sint,
    Int,
    Dint,
    Lint,
    Usint,
    Uint,
    Udint,
    Ulint,
    Real,
    Lreal,
    /// 8 bits; also how some devices give a BOOL array's bits.
    Byte,
    Word,
    /// 32 bits: how a Logix BOOL array's elements come.
    Dword,
    Lword,
    /// A structure (a UDT, a STRING, a timer), by its handle.
    Struct(u16),
    /// A type code this crate does not know.
    Other(u16),
}

impl Type {
    pub fn from_code(code: u16) -> Type {
        match code {
            0xC1 => Type::Bool,
            0xC2 => Type::Sint,
            0xC3 => Type::Int,
            0xC4 => Type::Dint,
            0xC5 => Type::Lint,
            0xC6 => Type::Usint,
            0xC7 => Type::Uint,
            0xC8 => Type::Udint,
            0xC9 => Type::Ulint,
            0xCA => Type::Real,
            0xCB => Type::Lreal,
            0xD1 => Type::Byte,
            0xD2 => Type::Word,
            0xD3 => Type::Dword,
            0xD4 => Type::Lword,
            code => Type::Other(code),
        }
    }

    /// Its type code; 0x02A0 for a structure.
    pub fn code(self) -> u16 {
        match self {
            Type::Bool => 0xC1,
            Type::Sint => 0xC2,
            Type::Int => 0xC3,
            Type::Dint => 0xC4,
            Type::Lint => 0xC5,
            Type::Usint => 0xC6,
            Type::Uint => 0xC7,
            Type::Udint => 0xC8,
            Type::Ulint => 0xC9,
            Type::Real => 0xCA,
            Type::Lreal => 0xCB,
            Type::Byte => 0xD1,
            Type::Word => 0xD2,
            Type::Dword => 0xD3,
            Type::Lword => 0xD4,
            Type::Struct(_) => STRUCT,
            Type::Other(code) => code,
        }
    }

    /// Bytes a value of it takes, for the types of a fixed size.
    pub fn size(self) -> Option<usize> {
        match self {
            Type::Bool | Type::Sint | Type::Usint | Type::Byte => Some(1),
            Type::Int | Type::Uint | Type::Word => Some(2),
            Type::Dint | Type::Udint | Type::Real | Type::Dword => Some(4),
            Type::Lint | Type::Ulint | Type::Lreal | Type::Lword => Some(8),
            Type::Struct(_) | Type::Other(_) => None,
        }
    }

    /// Whether its bits can be read and written one at a time.
    pub fn has_bits(self) -> bool {
        !matches!(
            self,
            Type::Bool | Type::Real | Type::Lreal | Type::Struct(_) | Type::Other(_)
        )
    }

    /// Its name in Logix: `DINT`, `REAL`.
    pub fn name(self) -> &'static str {
        match self {
            Type::Bool => "BOOL",
            Type::Sint => "SINT",
            Type::Int => "INT",
            Type::Dint => "DINT",
            Type::Lint => "LINT",
            Type::Usint => "USINT",
            Type::Uint => "UINT",
            Type::Udint => "UDINT",
            Type::Ulint => "ULINT",
            Type::Real => "REAL",
            Type::Lreal => "LREAL",
            Type::Byte => "BYTE",
            Type::Word => "WORD",
            Type::Dword => "DWORD",
            Type::Lword => "LWORD",
            Type::Struct(_) => "struct",
            Type::Other(_) => "unknown",
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Struct(handle) => write!(f, "struct 0x{handle:04X}"),
            Type::Other(code) => write!(f, "type 0x{code:04X}"),
            ty => f.write_str(ty.name()),
        }
    }
}

/// A value of a tag, or of one element or member of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Sint(i8),
    Int(i16),
    Dint(i32),
    Lint(i64),
    Usint(u8),
    Uint(u16),
    Udint(u32),
    Ulint(u64),
    Real(f32),
    Lreal(f64),
    Byte(u8),
    Word(u16),
    Dword(u32),
    Lword(u64),
    /// A structure's bytes as the controller holds them, with its handle.
    /// [`Value::string`] reads a STRING out of one.
    Struct {
        handle: u16,
        data: Vec<u8>,
    },
}

impl Value {
    pub fn ty(&self) -> Type {
        match self {
            Value::Bool(_) => Type::Bool,
            Value::Sint(_) => Type::Sint,
            Value::Int(_) => Type::Int,
            Value::Dint(_) => Type::Dint,
            Value::Lint(_) => Type::Lint,
            Value::Usint(_) => Type::Usint,
            Value::Uint(_) => Type::Uint,
            Value::Udint(_) => Type::Udint,
            Value::Ulint(_) => Type::Ulint,
            Value::Real(_) => Type::Real,
            Value::Lreal(_) => Type::Lreal,
            Value::Byte(_) => Type::Byte,
            Value::Word(_) => Type::Word,
            Value::Dword(_) => Type::Dword,
            Value::Lword(_) => Type::Lword,
            Value::Struct { handle, .. } => Type::Struct(*handle),
        }
    }

    /// A STRING (or a string type of the same shape, such as one made in
    /// Studio 5000 with fewer characters) holding `text`, of `size` bytes
    /// as the tag's type has: [`STRING_SIZE`] and [`STRING_HANDLE`] for
    /// Logix's STRING. Characters past U+00FF cannot be held.
    pub fn string(handle: u16, size: usize, text: &str) -> Result<Value, String> {
        let capacity = size.saturating_sub(4);
        let mut data = vec![0; size.max(4)];
        let mut len = 0;
        for c in text.chars() {
            let byte = u8::try_from(u32::from(c))
                .map_err(|_| format!("a Logix string cannot hold {c:?}"))?;
            if len == capacity {
                return Err(format!(
                    "{} characters do not fit a string of {capacity}",
                    text.chars().count()
                ));
            }
            data[4 + len] = byte;
            len += 1;
        }
        data[..4].copy_from_slice(&(len as u32).to_le_bytes());
        Ok(Value::Struct { handle, data })
    }

    /// The text of a STRING, or of a structure of its shape: a DINT length,
    /// then the characters. Bytes are taken as Latin-1, as Studio 5000
    /// shows them.
    pub fn as_string(&self) -> Option<String> {
        let Value::Struct { data, .. } = self else {
            return None;
        };
        let len = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let chars = data.get(4..4 + len)?;
        Some(chars.iter().map(|&b| char::from(b)).collect())
    }

    /// Bit `n` of an integer value.
    pub fn bit(&self, n: u8) -> Option<bool> {
        let (bits, size) = match *self {
            Value::Sint(v) => (u64::from(v as u8), 8),
            Value::Usint(v) | Value::Byte(v) => (u64::from(v), 8),
            Value::Int(v) => (u64::from(v as u16), 16),
            Value::Uint(v) | Value::Word(v) => (u64::from(v), 16),
            Value::Dint(v) => (u64::from(v as u32), 32),
            Value::Udint(v) | Value::Dword(v) => (u64::from(v), 32),
            Value::Lint(v) => (v as u64, 64),
            Value::Ulint(v) | Value::Lword(v) => (v, 64),
            _ => return None,
        };
        (u32::from(n) < size).then(|| (bits >> n) & 1 == 1)
    }

    /// The type and data of a Write Tag request for one element.
    pub(crate) fn encode(&self) -> (Vec<u8>, Vec<u8>) {
        let ty = self.ty();
        let mut code = ty.code().to_le_bytes().to_vec();
        let data = match self {
            Value::Bool(v) => vec![if *v { 0x01 } else { 0x00 }],
            Value::Sint(v) => v.to_le_bytes().to_vec(),
            Value::Int(v) => v.to_le_bytes().to_vec(),
            Value::Dint(v) => v.to_le_bytes().to_vec(),
            Value::Lint(v) => v.to_le_bytes().to_vec(),
            Value::Usint(v) | Value::Byte(v) => vec![*v],
            Value::Uint(v) | Value::Word(v) => v.to_le_bytes().to_vec(),
            Value::Udint(v) | Value::Dword(v) => v.to_le_bytes().to_vec(),
            Value::Ulint(v) | Value::Lword(v) => v.to_le_bytes().to_vec(),
            Value::Real(v) => v.to_le_bytes().to_vec(),
            Value::Lreal(v) => v.to_le_bytes().to_vec(),
            Value::Struct { handle, data } => {
                code.extend_from_slice(&handle.to_le_bytes());
                data.clone()
            }
        };
        (code, data)
    }

    /// The first element of `data`, a value of type `ty`. A structure
    /// takes all of it.
    pub fn decode(ty: Type, data: &[u8]) -> Result<Value, String> {
        fn take<const N: usize>(data: &[u8], ty: Type) -> Result<[u8; N], String> {
            data.get(..N)
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| format!("{} bytes are too few for a {ty}", data.len()))
        }
        Ok(match ty {
            Type::Bool => Value::Bool(take::<1>(data, ty)?[0] != 0),
            Type::Sint => Value::Sint(i8::from_le_bytes(take(data, ty)?)),
            Type::Int => Value::Int(i16::from_le_bytes(take(data, ty)?)),
            Type::Dint => Value::Dint(i32::from_le_bytes(take(data, ty)?)),
            Type::Lint => Value::Lint(i64::from_le_bytes(take(data, ty)?)),
            Type::Usint => Value::Usint(take::<1>(data, ty)?[0]),
            Type::Uint => Value::Uint(u16::from_le_bytes(take(data, ty)?)),
            Type::Udint => Value::Udint(u32::from_le_bytes(take(data, ty)?)),
            Type::Ulint => Value::Ulint(u64::from_le_bytes(take(data, ty)?)),
            Type::Real => Value::Real(f32::from_le_bytes(take(data, ty)?)),
            Type::Lreal => Value::Lreal(f64::from_le_bytes(take(data, ty)?)),
            Type::Byte => Value::Byte(take::<1>(data, ty)?[0]),
            Type::Word => Value::Word(u16::from_le_bytes(take(data, ty)?)),
            Type::Dword => Value::Dword(u32::from_le_bytes(take(data, ty)?)),
            Type::Lword => Value::Lword(u64::from_le_bytes(take(data, ty)?)),
            Type::Struct(handle) => Value::Struct {
                handle,
                data: data.to_vec(),
            },
            Type::Other(code) => {
                return Err(format!(
                    "the tag's type 0x{code:04X} is not one this crate reads"
                ))
            }
        })
    }
}

/// The type at the start of a Read Tag reply's data, and the data after
/// it.
pub(crate) fn split_typed(data: &[u8]) -> Result<(Type, &[u8]), String> {
    let code = data
        .get(..2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or("a read's answer has no type")?;
    if code == STRUCT {
        let handle = data
            .get(2..4)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or("a structure's answer has no handle")?;
        Ok((Type::Struct(handle), &data[4..]))
    } else {
        Ok((Type::from_code(code), &data[2..]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_go_out_and_back() {
        for value in [
            Value::Bool(true),
            Value::Sint(-5),
            Value::Int(-300),
            Value::Dint(70_000),
            Value::Lint(-1 << 40),
            Value::Usint(200),
            Value::Uint(60_000),
            Value::Udint(4_000_000_000),
            Value::Ulint(u64::MAX),
            Value::Real(1.5),
            Value::Lreal(-2.25),
            Value::Dword(0x8000_0001),
            Value::Struct {
                handle: 0x1234,
                data: vec![1, 2, 3],
            },
        ] {
            let (code, data) = value.encode();
            let mut typed = code;
            typed.extend_from_slice(&data);
            let (ty, rest) = split_typed(&typed).unwrap();
            assert_eq!(Value::decode(ty, rest).unwrap(), value);
        }
    }

    #[test]
    fn a_string_is_a_length_then_its_characters() {
        let text = Value::string(STRING_HANDLE, STRING_SIZE, "Línea 1").unwrap();
        let Value::Struct { handle, data } = &text else {
            panic!()
        };
        assert_eq!(*handle, STRING_HANDLE);
        assert_eq!(data.len(), STRING_SIZE);
        assert_eq!(&data[..4], &7u32.to_le_bytes());
        assert_eq!(data[5], 0xED);
        assert_eq!(text.as_string().unwrap(), "Línea 1");
        assert!(Value::string(STRING_HANDLE, 8, "too long").is_err());
        assert!(Value::string(STRING_HANDLE, STRING_SIZE, "\u{263A}").is_err());
        // A length past the data is not a string.
        let bad = Value::Struct {
            handle: 1,
            data: vec![9, 0, 0, 0, b'a'],
        };
        assert_eq!(bad.as_string(), None);
    }

    #[test]
    fn bits_of_integers() {
        assert_eq!(Value::Dint(1 << 31).bit(31), Some(true));
        assert_eq!(Value::Dint(1 << 31).bit(30), Some(false));
        assert_eq!(Value::Sint(-1).bit(7), Some(true));
        assert_eq!(Value::Sint(-1).bit(8), None);
        assert_eq!(Value::Real(1.0).bit(0), None);
        assert!(Type::Dint.has_bits());
        assert!(!Type::Real.has_bits());
    }

    #[test]
    fn too_few_bytes_is_an_error() {
        assert!(Value::decode(Type::Dint, &[1, 2]).is_err());
        assert!(Value::decode(Type::Other(0xA0), &[1]).is_err());
        assert!(split_typed(&[0xA0, 0x02, 0x01]).is_err());
    }
}
