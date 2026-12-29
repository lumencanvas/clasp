//! Protocols that address a device's memory in areas: a run of bits,
//! bytes or words read in blocks (Modbus, S7, SLMP, FINS). Such a protocol
//! implements [`Memory`], which only says what its areas are and moves
//! bytes; [`MemoryDriver`] plans the blocks, decodes and encodes values,
//! and splits a block the device refuses.

mod driver;
pub mod plan;

pub use driver::MemoryDriver;

use async_trait::async_trait;
use clasp_core::Value;

use crate::datatype::{Kind, Order};
use crate::driver::{DriverError, Sources};
use crate::point::{Access, PointConfig};

/// The options every memory protocol takes, besides the common ones.
pub const OPTIONS: &[&str] = &["max_gap", "max_block"];

/// Where a point's value is: an area of the device, and an offset in it
/// counted in the area's units. `bit` picks one bit of a word (a bool kept
/// in a register).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Location {
    /// The protocol's own number for the area, the same for every point
    /// in it. Blocks never span two areas.
    pub area: u32,
    pub offset: u32,
    pub bit: Option<u8>,
}

/// One area of a device's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AreaInfo {
    /// What it is called, for messages ("holding registers").
    pub name: &'static str,
    pub unit: Unit,
    /// The most units one read may take.
    pub max_units: u32,
    pub readable: bool,
    pub writable: bool,
}

/// What an area is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Each unit is a bit (Modbus coils): a read gives one byte, 0 or 1,
    /// for each.
    Bit,
    /// Each unit is this many bytes (2 for Modbus registers, 1 for S7).
    Bytes(u8),
}

impl AreaInfo {
    /// How many units a value `size` bytes long (see [`Memory::size`])
    /// takes here.
    pub fn units(&self, size: u32, bit: Option<u8>) -> u32 {
        match self.unit {
            Unit::Bit => 1,
            Unit::Bytes(_) if bit.is_some() => 1,
            Unit::Bytes(n) => size.div_ceil(u32::from(n)).max(1),
        }
    }

    /// How many bytes a read of `units` gives.
    pub fn bytes(&self, units: u32) -> usize {
        match self.unit {
            Unit::Bit => units as usize,
            Unit::Bytes(n) => units as usize * usize::from(n),
        }
    }
}

/// One read: `count` units of `area` from `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub area: u32,
    pub start: u32,
    pub count: u32,
}

/// What to write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Written<'a> {
    /// One bit: a coil, or a bit of a word when the location has `bit`.
    Bit(bool),
    /// Whole units, laid out as the device holds them.
    Bytes(&'a [u8]),
}

/// A memory protocol, as [`MemoryDriver`] uses it.
#[async_trait]
pub trait Memory: Send + 'static {
    /// What is being talked to, for the status and logs.
    fn describe(&self) -> String;

    /// Where `source`, in the protocol's own syntax (`40001`, `hr:0`),
    /// is, for a value of `kind`. Refuses, saying why, a source it does not
    /// read or a kind the area cannot hold.
    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String>;

    /// The kind a point at `source` gets when its config names none: bool
    /// for a bit, for instance. Refuses, saying why, a source it does not
    /// read.
    fn default_kind(&self, source: &str) -> Result<Kind, String>;

    /// What area `area` is.
    fn area(&self, area: u32) -> AreaInfo;

    /// Connect, or connect again after a [`DriverError::Link`].
    async fn connect(&mut self) -> Result<(), DriverError>;

    async fn disconnect(&mut self);

    /// Read `count` units of `area` from `start`: for a bit area one byte
    /// for each, 0 or 1; otherwise the bytes as the device sends them.
    async fn read(&mut self, area: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError>;

    /// Read each span, as [`read`](Self::read) does, in as few requests as
    /// the protocol allows. A span the device refuses fails alone, with a
    /// [`DriverError::Device`]; a link that fails fails the whole call.
    /// One read after another unless the protocol does better.
    async fn read_many(
        &mut self,
        spans: &[Span],
    ) -> Result<Vec<Result<Vec<u8>, DriverError>>, DriverError> {
        let mut out = Vec::with_capacity(spans.len());
        for span in spans {
            match self.read(span.area, span.start, span.count).await {
                Err(DriverError::Link(why)) => return Err(DriverError::Link(why)),
                result => out.push(result),
            }
        }
        Ok(out)
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError>;

    /// How many bytes a value of `kind` takes in this protocol's memory:
    /// [`Kind::bytes`] unless it lays a kind out its own way (an S7 STRING
    /// has two bytes of lengths before its characters).
    fn size(&self, kind: Kind) -> u32 {
        kind.bytes()
    }

    /// The value in `raw`, [`size`](Self::size) bytes long.
    fn decode(&self, kind: Kind, raw: &[u8], order: Order) -> Result<Value, String> {
        kind.decode(raw, order)
    }

    /// The bytes to write for `value`, and how many units past the point's
    /// start they go, for a layout with parts a write must leave alone.
    fn encode(&self, kind: Kind, value: &Value, order: Order) -> Result<(u32, Vec<u8>), String> {
        Ok((0, kind.encode(value, order)?))
    }
}

/// A memory protocol checks a point by placing it: the source must parse,
/// the kind fit the area, a written point be in an area that is written,
/// and the value fit in one read.
impl<M: Memory + ?Sized> Sources for M {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        if kind == Some(Kind::String(0)) {
            return Err("a string here needs a length in bytes".into());
        }
        let kind = match kind {
            Some(kind) => kind,
            None => self.default_kind(&point.source)?,
        };
        let location = self.locate(&point.source, kind)?;
        let area = self.area(location.area);
        if access.writable() && !area.writable {
            return Err(format!("{} cannot be written", area.name));
        }
        if access.readable() && !area.readable {
            return Err(format!(
                "{} can only be written: give the point access \"write\"",
                area.name
            ));
        }
        if area.units(self.size(kind), location.bit) > area.max_units {
            return Err(format!(
                "a {} this long is more than one read of {} takes",
                kind.name(),
                area.name
            ));
        }
        Ok(Some(kind))
    }
}

/// How reads are merged: `max_gap` unread units allowed inside one read,
/// and `max_block`, a lower read limit than the protocol's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Planning {
    pub max_gap: u32,
    pub max_block: Option<u32>,
}

impl Planning {
    /// The planning options in a bridge's options.
    pub fn from_options(options: &serde_json::Value) -> Result<Planning, String> {
        let number = |key: &str| -> Result<Option<u32>, String> {
            match options.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .map(Some)
                    .ok_or_else(|| format!("{key} is a whole number")),
            }
        };
        let max_block = number("max_block")?;
        if max_block == Some(0) {
            return Err("max_block must be at least 1".into());
        }
        Ok(Planning {
            max_gap: number("max_gap")?.unwrap_or(0),
            max_block,
        })
    }
}
