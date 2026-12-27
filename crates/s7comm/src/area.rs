//! The memory areas of an S7 PLC.

use std::fmt;

/// A memory area of an S7 PLC, as S7comm addresses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Area {
    /// The process image of the inputs (`I`, or `E` in German).
    Inputs,
    /// The process image of the outputs (`Q`, or `A` in German).
    Outputs,
    /// Flags, also called markers or Merker (`M`).
    Flags,
    /// A data block (`DB`), by number.
    DataBlock(u16),
    /// Peripheral I/O, read from and written to the modules themselves
    /// rather than the process image (`PI`, `PQ`).
    Peripheral,
    /// S7 timers (`T`), two bytes each, counted by number.
    Timers,
    /// S7 counters (`C`, or `Z` in German), two bytes each, counted by
    /// number.
    Counters,
}

impl Area {
    /// The area's code in an S7comm item.
    pub(crate) fn code(self) -> u8 {
        match self {
            Area::Peripheral => 0x80,
            Area::Inputs => 0x81,
            Area::Outputs => 0x82,
            Area::Flags => 0x83,
            Area::DataBlock(_) => 0x84,
            Area::Counters => 0x1C,
            Area::Timers => 0x1D,
        }
    }

    #[cfg(feature = "server")]
    pub(crate) fn from_code(code: u8, db: u16) -> Option<Area> {
        Some(match code {
            0x80 => Area::Peripheral,
            0x81 => Area::Inputs,
            0x82 => Area::Outputs,
            0x83 => Area::Flags,
            0x84 => Area::DataBlock(db),
            0x1C => Area::Counters,
            0x1D => Area::Timers,
            _ => return None,
        })
    }

    /// The data block's number; 0 for every other area.
    pub fn db(self) -> u16 {
        match self {
            Area::DataBlock(n) => n,
            _ => 0,
        }
    }

    /// How many bytes one step of an address is: 2 for timers and
    /// counters, which are counted by number, and 1 for every other area,
    /// which is counted in bytes.
    pub fn unit(self) -> u32 {
        match self {
            Area::Timers | Area::Counters => 2,
            _ => 1,
        }
    }

    /// What it is called, for messages.
    pub fn name(self) -> &'static str {
        match self {
            Area::Inputs => "inputs",
            Area::Outputs => "outputs",
            Area::Flags => "flags",
            Area::DataBlock(_) => "data block",
            Area::Peripheral => "peripheral I/O",
            Area::Timers => "timers",
            Area::Counters => "counters",
        }
    }
}

/// The area as S7 addresses begin: `I`, `Q`, `M`, `DB1`, `P`, `T`, `C`.
impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Area::Inputs => f.write_str("I"),
            Area::Outputs => f.write_str("Q"),
            Area::Flags => f.write_str("M"),
            Area::DataBlock(n) => write!(f, "DB{n}"),
            Area::Peripheral => f.write_str("P"),
            Area::Timers => f.write_str("T"),
            Area::Counters => f.write_str("C"),
        }
    }
}
