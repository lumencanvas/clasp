//! Omron memory areas, and addresses as CX-Programmer and Sysmac Studio
//! write them (`D100`, `W10.03`, `0.01`, `H5`, `E0_100`, `T5`).

use std::fmt;

/// A memory area of a CS, CJ, CP, NJ or NX CPU (CS mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Area {
    /// CIO: I/O, data link and work bits (`0.01`, `CIO100`).
    Cio,
    /// Work area (`W10`).
    Work,
    /// Holding area, kept through power off (`H5`).
    Holding,
    /// Auxiliary area: system flags and settings (`A100`). Words below
    /// A448 are read only.
    Auxiliary,
    /// Data memory (`D100`).
    Dm,
    /// Extended data memory, bank 0 to C (`E0_100`, `EC_5`; banks past 9
    /// are written in hex).
    Em(u8),
    /// Extended data memory, the bank the program last chose (`E100`).
    EmCurrent,
    /// Timers: a present value, or as a bit the completion flag (`T5`).
    Timer,
    /// Counters: a present value, or as a bit the completion flag (`C5`).
    Counter,
}

/// The last word of data memory and of each extended memory bank.
const LAST: u32 = 32767;

/// The last extended memory bank FINS reaches with the codes here.
pub const LAST_BANK: u8 = 0x0C;

impl Area {
    /// Its memory area code for words (or, for a timer or counter, the
    /// present value).
    pub fn word_code(self) -> u8 {
        match self {
            Area::Cio => 0xB0,
            Area::Work => 0xB1,
            Area::Holding => 0xB2,
            Area::Auxiliary => 0xB3,
            Area::Dm => 0x82,
            Area::Em(bank) => 0xA0 + bank.min(LAST_BANK),
            Area::EmCurrent => 0x98,
            Area::Timer | Area::Counter => 0x89,
        }
    }

    /// Its memory area code for bits (for a timer or counter, the
    /// completion flag). Extended memory's current bank has none.
    pub fn bit_code(self) -> Option<u8> {
        Some(match self {
            Area::Cio => 0x30,
            Area::Work => 0x31,
            Area::Holding => 0x32,
            Area::Auxiliary => 0x33,
            Area::Dm => 0x02,
            Area::Em(bank) => 0x20 + bank.min(LAST_BANK),
            Area::EmCurrent => return None,
            Area::Timer | Area::Counter => 0x09,
        })
    }

    /// Where its number 0 is in FINS addresses: counters follow timers.
    pub fn base(self) -> u32 {
        match self {
            Area::Counter => 0x8000,
            _ => 0,
        }
    }

    /// Whether a bit of it is one item of its own (a timer's or counter's
    /// completion flag), not one of sixteen in a word.
    pub fn flags(self) -> bool {
        matches!(self, Area::Timer | Area::Counter)
    }

    /// The last word (or timer, or counter) number any CPU has. A CPU
    /// with less refuses the rest itself.
    pub fn last(self) -> u32 {
        match self {
            Area::Cio => 6143,
            Area::Work => 511,
            // H512 to H1535 hold function block instances on a CS1-H or CJ.
            Area::Holding => 1535,
            // A CJ2 has auxiliary words up to A11535.
            Area::Auxiliary => 11535,
            Area::Timer | Area::Counter => 4095,
            _ => LAST,
        }
    }

    /// Whether `word` of it may be written: the auxiliary area's first 448
    /// words are the system's.
    pub fn writable(self, word: u32) -> bool {
        !(self == Area::Auxiliary && word < 448)
    }

    /// What it is called, for messages.
    pub fn describe(self) -> &'static str {
        match self {
            Area::Cio => "CIO",
            Area::Work => "work area",
            Area::Holding => "holding area",
            Area::Auxiliary => "auxiliary area",
            Area::Dm => "data memory",
            Area::Em(_) | Area::EmCurrent => "extended data memory",
            Area::Timer => "timers",
            Area::Counter => "counters",
        }
    }

    /// The area whose word code is `code`, and the number `address`
    /// names there. Counters and timers share a code.
    pub fn from_word_code(code: u8, address: u32) -> Option<(Area, u32)> {
        let area = match code {
            0xB0 => Area::Cio,
            0xB1 => Area::Work,
            0xB2 => Area::Holding,
            0xB3 => Area::Auxiliary,
            0x82 => Area::Dm,
            0x98 => Area::EmCurrent,
            0xA0..=0xAC => Area::Em(code - 0xA0),
            0x89 if address >= 0x8000 => return Some((Area::Counter, address - 0x8000)),
            0x89 => Area::Timer,
            _ => return None,
        };
        Some((area, address))
    }

    /// The area whose bit code is `code`, and the number `address` names.
    pub fn from_bit_code(code: u8, address: u32) -> Option<(Area, u32)> {
        let area = match code {
            0x30 => Area::Cio,
            0x31 => Area::Work,
            0x32 => Area::Holding,
            0x33 => Area::Auxiliary,
            0x02 => Area::Dm,
            0x20..=0x2C => Area::Em(code - 0x20),
            0x09 if address >= 0x8000 => return Some((Area::Counter, address - 0x8000)),
            0x09 => Area::Timer,
            _ => return None,
        };
        Some((area, address))
    }
}

impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Area::Cio => f.write_str("CIO"),
            Area::Work => f.write_str("W"),
            Area::Holding => f.write_str("H"),
            Area::Auxiliary => f.write_str("A"),
            Area::Dm => f.write_str("D"),
            Area::Em(bank) => write!(f, "E{bank:X}_"),
            Area::EmCurrent => f.write_str("E"),
            Area::Timer => f.write_str("T"),
            Area::Counter => f.write_str("C"),
        }
    }
}

/// Where a value is: an area, a word (or timer or counter number), and
/// for one bit of a word the bit, 0 to 15.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub area: Area,
    pub word: u32,
    pub bit: Option<u8>,
}

impl Address {
    /// Read an address as CX-Programmer writes it: `D100`, `DM100`,
    /// `W10.03` and `H5.15` for a bit, `0.01` or `CIO0.01` for a CIO bit,
    /// `A448`, `E0_100` for bank 0 of extended memory, `E100` for its
    /// current bank, `T5` and `C5` for a timer or counter (its present
    /// value, or as a bool its completion flag).
    pub fn parse(text: &str) -> Result<Address, String> {
        let text = text.trim();
        let upper = text.to_ascii_uppercase().replace(' ', "");
        let (area, rest) = split_area(&upper)
            .ok_or_else(|| format!("{text}: not an Omron address, such as D100 or W10.03"))?;
        let (word, bit) = match rest.split_once('.') {
            Some((word, bit)) => {
                let n: u8 = bit
                    .parse()
                    .ok()
                    .filter(|n| *n < 16)
                    .ok_or_else(|| format!("{text}: a bit is 00 to 15, such as W10.03"))?;
                (word, Some(n))
            }
            None => (rest, None),
        };
        let word: u32 = word
            .parse()
            .map_err(|_| format!("{text}: the word is a decimal number, such as D100"))?;
        if word > area.last() {
            return Err(format!(
                "{text}: past the {}, which ends at {}",
                area.describe(),
                area.last()
            ));
        }
        if bit.is_some() && area.flags() {
            return Err(format!(
                "{text}: a timer or counter has no bits; as a bool it is its completion flag"
            ));
        }
        if bit.is_some() && area == Area::EmCurrent {
            return Err(format!(
                "{text}: a bit of extended memory needs its bank, such as E0_{word}.{:02}",
                bit.unwrap_or(0)
            ));
        }
        Ok(Address { area, word, bit })
    }
}

/// The area an address starts with, and what follows.
fn split_area(upper: &str) -> Option<(Area, &str)> {
    // A CIO address may have no letters at all.
    if upper.starts_with(|c: char| c.is_ascii_digit()) {
        return Some((Area::Cio, upper));
    }
    for (prefix, area) in [
        ("CIO", Area::Cio),
        ("DM", Area::Dm),
        ("TIM", Area::Timer),
        ("CNT", Area::Counter),
        ("W", Area::Work),
        ("H", Area::Holding),
        ("A", Area::Auxiliary),
        ("D", Area::Dm),
        ("T", Area::Timer),
        ("C", Area::Counter),
    ] {
        if let Some(rest) = upper.strip_prefix(prefix) {
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                return Some((area, rest));
            }
        }
    }
    let rest = upper.strip_prefix('E')?;
    match rest.split_once('_') {
        Some((bank, rest)) => {
            let bank = u8::from_str_radix(bank, 16)
                .ok()
                .filter(|b| *b <= LAST_BANK)?;
            Some((Area::Em(bank), rest))
        }
        None => Some((Area::EmCurrent, rest)),
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.area {
            Area::Cio => write!(f, "{}", self.word)?,
            area => write!(f, "{area}{}", self.word)?,
        }
        if let Some(bit) = self.bit {
            write!(f, ".{bit:02}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "area_tests.rs"]
mod tests;
