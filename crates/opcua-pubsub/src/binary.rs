//! The OPC UA binary encoding's primitives (Part 6, 5.2): little endian
//! numbers, length prefixed strings and arrays, read with every length
//! checked against what is left before anything is kept.

use crate::error::{Error, Result};

/// How deep values may nest (a Variant holding a DataValue holding a
/// Variant, a DiagnosticInfo holding another): enough for any real
/// message, and a stop for a hostile one.
pub(crate) const MOST_DEPTH: u8 = 16;

/// Reads a message from the front.
pub(crate) struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

macro_rules! number {
    ($name:ident, $ty:ty, $n:expr, $what:expr) => {
        pub(crate) fn $name(&mut self) -> Result<$ty> {
            let bytes = self.take($n, $what)?;
            let mut raw = [0u8; $n];
            raw.copy_from_slice(bytes);
            Ok(<$ty>::from_le_bytes(raw))
        }
    };
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len() - self.at
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// The next `n` bytes.
    pub(crate) fn take(&mut self, n: usize, what: &'static str) -> Result<&'a [u8]> {
        if n > self.remaining() {
            return Err(Error::Truncated(what));
        }
        let bytes = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(bytes)
    }

    /// The next `n` bytes as a reader of their own.
    pub(crate) fn part(&mut self, n: usize, what: &'static str) -> Result<Reader<'a>> {
        Ok(Reader::new(self.take(n, what)?))
    }

    /// Everything left.
    pub(crate) fn rest(&mut self) -> &'a [u8] {
        let bytes = &self.data[self.at..];
        self.at = self.data.len();
        bytes
    }

    pub(crate) fn u8(&mut self, what: &'static str) -> Result<u8> {
        Ok(self.take(1, what)?[0])
    }

    pub(crate) fn boolean(&mut self, what: &'static str) -> Result<bool> {
        Ok(self.u8(what)? != 0)
    }

    number!(u16, u16, 2, "a UInt16");
    number!(i16, i16, 2, "an Int16");
    number!(u32, u32, 4, "a UInt32");
    number!(i32, i32, 4, "an Int32");
    number!(u64, u64, 8, "a UInt64");
    number!(i64, i64, 8, "an Int64");
    number!(f32, f32, 4, "a Float");
    number!(f64, f64, 8, "a Double");

    /// An array's length: None for a null array. `least` is the fewest
    /// bytes one element takes, so a length the rest cannot hold is
    /// refused before anything is allocated.
    pub(crate) fn length(&mut self, least: usize, what: &'static str) -> Result<Option<usize>> {
        let n = self.i32()?;
        if n == -1 {
            return Ok(None);
        }
        if n < 0 {
            return Err(Error::invalid(format!("{what} has a length of {n}")));
        }
        let n = n as usize;
        if n > self.remaining() / least.max(1) {
            return Err(Error::invalid(format!(
                "{what} says it holds {n}, more than the message has room for"
            )));
        }
        Ok(Some(n))
    }

    /// A length prefixed byte string; None when null.
    pub(crate) fn byte_string(&mut self, what: &'static str) -> Result<Option<Vec<u8>>> {
        match self.length(1, what)? {
            None => Ok(None),
            Some(n) => Ok(Some(self.take(n, what)?.to_vec())),
        }
    }

    /// A UTF-8 string; null reads as empty. Bytes that are not UTF-8 are
    /// replaced rather than refused, as a value is worth more than its
    /// spelling.
    pub(crate) fn string(&mut self, what: &'static str) -> Result<String> {
        Ok(self
            .byte_string(what)?
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default())
    }

    /// A string that may be null.
    pub(crate) fn optional_string(&mut self, what: &'static str) -> Result<Option<String>> {
        Ok(self
            .byte_string(what)?
            .map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    /// An array read element by element.
    pub(crate) fn array<T>(
        &mut self,
        least: usize,
        what: &'static str,
        mut each: impl FnMut(&mut Reader<'a>) -> Result<T>,
    ) -> Result<Vec<T>> {
        let n = self.length(least, what)?.unwrap_or(0);
        // Room for what is read, as it is read: a count is a claim.
        let mut out = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            out.push(each(self)?);
        }
        Ok(out)
    }
}

/// Writes a message.
#[derive(Default)]
pub(crate) struct Writer {
    pub(crate) out: Vec<u8>,
}

impl Writer {
    pub(crate) fn new() -> Writer {
        Writer::default()
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.out.push(v);
    }

    pub(crate) fn boolean(&mut self, v: bool) {
        self.out.push(u8::from(v));
    }

    pub(crate) fn u16(&mut self, v: u16) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn i16(&mut self, v: i16) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn i32(&mut self, v: i32) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn i64(&mut self, v: i64) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn f32(&mut self, v: f32) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn f64(&mut self, v: f64) {
        self.out.extend(v.to_le_bytes());
    }

    pub(crate) fn bytes(&mut self, v: &[u8]) {
        self.out.extend_from_slice(v);
    }

    /// An array or string length.
    pub(crate) fn length(&mut self, n: usize, what: &str) -> Result<()> {
        let n = i32::try_from(n).map_err(|_| Error::encode(format!("{what} is too long")))?;
        self.i32(n);
        Ok(())
    }

    pub(crate) fn byte_string(&mut self, v: &[u8]) -> Result<()> {
        self.length(v.len(), "a byte string")?;
        self.bytes(v);
        Ok(())
    }

    pub(crate) fn string(&mut self, v: &str) -> Result<()> {
        self.length(v.len(), "a string")?;
        self.bytes(v.as_bytes());
        Ok(())
    }

    pub(crate) fn array<T>(
        &mut self,
        items: &[T],
        what: &str,
        mut each: impl FnMut(&mut Writer, &T) -> Result<()>,
    ) -> Result<()> {
        self.length(items.len(), what)?;
        for item in items {
            each(self, item)?;
        }
        Ok(())
    }
}
