//! What a protocol adapter provides: where a point is in the device's
//! memory, how big a read may be, and the reads and writes themselves.
//!
//! Register-style protocols (Modbus, S7, SLMP, FINS) all address memory
//! areas: a run of bits, bytes or words that can be read in blocks. The
//! gateway plans blocks, decodes values and polls; a driver only says what
//! its areas are and moves bytes.

use async_trait::async_trait;

use crate::datatype::Kind;

/// Where a point's value is: an area of the device, and an offset in it
/// counted in the area's units. `bit` picks one bit of a word (a bool kept
/// in a register).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Location {
    /// The driver's own number for the area, the same for every point in
    /// it. Blocks never span two areas.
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
    pub writable: bool,
}

/// What an area is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Each unit is a bit (Modbus coils): a read gives one byte, 0 or 1,
    /// for each.
    Bit,
    /// Each unit is this many bytes (2 for Modbus registers).
    Bytes(u8),
}

impl AreaInfo {
    /// How many units a value of `kind` takes here.
    pub fn units(&self, kind: Kind, bit: Option<u8>) -> u32 {
        match self.unit {
            Unit::Bit => 1,
            Unit::Bytes(_) if bit.is_some() => 1,
            Unit::Bytes(n) => kind.bytes().div_ceil(u32::from(n)).max(1),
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

/// What to write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Written<'a> {
    /// One bit: a coil, or a bit of a word when the location has `bit`.
    Bit(bool),
    /// Whole units, laid out as the device holds them.
    Bytes(&'a [u8]),
}

/// Why a read or write failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DriverError {
    /// The connection is gone or not answering: the gateway reconnects.
    #[error("{0}")]
    Link(String),
    /// The device answered with a refusal (an exception): the connection
    /// is fine, the points involved are bad.
    #[error("{0}")]
    Device(String),
}

/// A protocol, as the gateway uses it.
#[async_trait]
pub trait Driver: Send + 'static {
    /// What is being talked to, for the status and logs, such as
    /// `modbus 10.0.0.5:502 unit 1`.
    fn describe(&self) -> String;

    /// Where `source`, in the protocol's own syntax (`40001`, `hr:0`),
    /// is, for a value of `kind`. Refuses, saying why, a source it does not
    /// read or a kind the area cannot hold.
    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String>;

    /// The kind a point gets when its config names none: bool for a bit
    /// area, for instance.
    fn default_kind(&self, location: &Location) -> Kind;

    /// What area `area` is.
    fn area(&self, area: u32) -> AreaInfo;

    /// Connect, or connect again after a [`DriverError::Link`].
    async fn connect(&mut self) -> Result<(), DriverError>;

    async fn disconnect(&mut self);

    /// Read `count` units of `area` from `start`: for a bit area one byte
    /// for each, 0 or 1; otherwise the bytes as the device sends them.
    async fn read(&mut self, area: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError>;

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError>;
}
