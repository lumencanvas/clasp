//! Bounds-checked reading and writing of payload bytes, and the values in
//! them. Received bytes are never indexed directly: a frame may be cut short
//! or claim lengths it does not have.

use crate::{val, Value, HEADER_SIZE, MAGIC};

/// The payload of a received frame. `None` if the frame is truncated, is not
/// CLASP, or is encrypted or compressed, which this crate cannot read.
pub fn frame_payload(frame: &[u8]) -> Option<&[u8]> {
    let mut r = Reader::new(frame);
    if r.u8()? != MAGIC {
        return None;
    }
    let flags = r.u8()?;
    if flags & 0x18 != 0 {
        return None;
    }
    let len = r.u16()? as usize;
    if flags & 0x20 != 0 {
        r.u64()?; // timestamp
    }
    r.take(len)
}

/// Reads from the front of a buffer; every read is `None` past the end.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    pub(crate) fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.buf.get(..len)?;
        self.buf = &self.buf[len..];
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_be_bytes)
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub(crate) fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_be_bytes)
    }

    pub(crate) fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u16()? as usize;
        self.take(len)
    }

    pub(crate) fn str(&mut self) -> Option<&'a str> {
        core::str::from_utf8(self.bytes()?).ok()
    }

    /// The data of a value whose type code came before it.
    pub(crate) fn value(&mut self, vtype: u8) -> Option<ValueRef<'a>> {
        self.value_at(vtype, 0)
    }

    fn value_at(&mut self, vtype: u8, depth: u8) -> Option<ValueRef<'a>> {
        Some(match vtype {
            val::NULL => ValueRef::Null,
            val::BOOL => ValueRef::Bool(self.u8()? != 0),
            val::I8 => ValueRef::Int(i8::from_be_bytes(self.array()?) as i64),
            val::I16 => ValueRef::Int(i16::from_be_bytes(self.array()?) as i64),
            val::I32 => ValueRef::Int(i32::from_be_bytes(self.array()?) as i64),
            val::I64 => ValueRef::Int(i64::from_be_bytes(self.array()?)),
            val::F32 => ValueRef::Float(f32::from_be_bytes(self.array()?) as f64),
            val::F64 => ValueRef::Float(f64::from_be_bytes(self.array()?)),
            val::STRING => ValueRef::Str(self.str()?),
            val::BYTES => ValueRef::Bytes(self.bytes()?),
            val::ARRAY | val::MAP => {
                // Read past it, so that what follows can be read. The limit
                // bounds the stack a hostile frame can use.
                if depth == MAX_NESTING {
                    return None;
                }
                for _ in 0..self.u16()? {
                    if vtype == val::MAP {
                        self.bytes()?;
                    }
                    let item = self.u8()?;
                    self.value_at(item, depth + 1)?;
                }
                ValueRef::Nested
            }
            _ => return None,
        })
    }
}

/// How deep arrays and maps may nest before a frame is refused.
const MAX_NESTING: u8 = 8;

/// A received value. Strings and bytes point into the received frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ValueRef<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Bytes(&'a [u8]),
    /// An array or a map. This crate does not decode their contents.
    Nested,
}

impl<'a> ValueRef<'a> {
    pub fn as_int(&self) -> Option<i64> {
        self.to_value()?.as_int()
    }

    pub fn as_float(&self) -> Option<f64> {
        self.to_value()?.as_float()
    }

    pub fn as_bool(&self) -> Option<bool> {
        self.to_value()?.as_bool()
    }

    pub fn as_str(&self) -> Option<&'a str> {
        match self {
            ValueRef::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        match self {
            ValueRef::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// The value on its own, if it is one of the types [`Value`] can hold.
    pub fn to_value(&self) -> Option<Value> {
        Some(match *self {
            ValueRef::Null => Value::Null,
            ValueRef::Bool(b) => Value::Bool(b),
            ValueRef::Int(i) => Value::Int(i),
            ValueRef::Float(f) => Value::Float(f),
            ValueRef::Str(_) | ValueRef::Bytes(_) | ValueRef::Nested => return None,
        })
    }
}

impl From<Value> for ValueRef<'_> {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => ValueRef::Null,
            Value::Bool(b) => ValueRef::Bool(b),
            Value::Int(i) => ValueRef::Int(i),
            Value::Float(f) => ValueRef::Float(f),
        }
    }
}

impl From<&Value> for ValueRef<'_> {
    fn from(value: &Value) -> Self {
        (*value).into()
    }
}

impl<'a> From<&'a str> for ValueRef<'a> {
    fn from(value: &'a str) -> Self {
        ValueRef::Str(value)
    }
}

/// Writes to a buffer, and remembers if anything did not fit, so that a
/// message is written whole or not at all.
pub(crate) struct Writer<'b> {
    buf: &'b mut [u8],
    /// `None` once something did not fit.
    pos: Option<usize>,
}

impl<'b> Writer<'b> {
    pub(crate) fn new(buf: &'b mut [u8]) -> Self {
        Self { buf, pos: Some(0) }
    }

    pub(crate) fn put(&mut self, bytes: &[u8]) -> &mut Self {
        self.pos = self.pos.and_then(|pos| {
            let end = pos + bytes.len();
            self.buf.get_mut(pos..end)?.copy_from_slice(bytes);
            Some(end)
        });
        self
    }

    /// Length-prefixed bytes.
    pub(crate) fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        match u16::try_from(bytes.len()) {
            Ok(len) => self.put(&len.to_be_bytes()).put(bytes),
            Err(_) => {
                self.pos = None;
                self
            }
        }
    }

    /// The type code and data of a value in SET, where the code comes before
    /// the address. An array or map cannot be written.
    pub(crate) fn value(&mut self, value: &ValueRef<'_>) -> &mut Self {
        match value {
            ValueRef::Null => self,
            ValueRef::Bool(b) => self.put(&[*b as u8]),
            ValueRef::Int(i) => self.put(&i.to_be_bytes()),
            ValueRef::Float(f) => self.put(&f.to_be_bytes()),
            ValueRef::Str(s) => self.bytes(s.as_bytes()),
            ValueRef::Bytes(b) => self.bytes(b),
            ValueRef::Nested => {
                self.pos = None;
                self
            }
        }
    }

    /// Bytes written, or 0 if they did not all fit.
    pub(crate) fn finish(&self) -> usize {
        self.pos.unwrap_or(0)
    }
}

pub(crate) fn type_code(value: &ValueRef<'_>) -> u8 {
    match value {
        ValueRef::Null => val::NULL,
        ValueRef::Bool(_) => val::BOOL,
        ValueRef::Int(_) => val::I64,
        ValueRef::Float(_) => val::F64,
        ValueRef::Str(_) => val::STRING,
        ValueRef::Bytes(_) => val::BYTES,
        ValueRef::Nested => val::MAP,
    }
}

/// Write a frame around the payload `encode` writes. 0 if it does not fit.
pub(crate) fn frame(buf: &mut [u8], encode: impl FnOnce(&mut [u8]) -> usize) -> usize {
    let Some(payload) = buf.get_mut(HEADER_SIZE..) else {
        return 0;
    };
    let len = encode(payload);
    if len == 0 || len > u16::MAX as usize {
        return 0;
    }
    crate::encode_header(buf, 0, len) + len
}
