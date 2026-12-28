//! S7 addresses as STEP 7 and TIA Portal write them.

use std::str::FromStr;

use crate::area::Area;

/// The largest byte offset an S7comm item can name: its address is 24
/// bits, the low 3 of them a bit number.
pub const MAX_OFFSET: u32 = 0x1F_FFFF;

/// How much of an area an address names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    /// One bit of a byte (`X`, or a bit number after a dot).
    Bit,
    /// A byte (`B`).
    Byte,
    /// A word, 2 bytes (`W`).
    Word,
    /// A double word, 4 bytes (`D`).
    DWord,
    /// One timer or counter, 2 bytes.
    Element,
}

impl Size {
    /// How many bytes it is; a bit is in one byte.
    pub fn bytes(self) -> u32 {
        match self {
            Size::Bit | Size::Byte => 1,
            Size::Word | Size::Element => 2,
            Size::DWord => 4,
        }
    }
}

/// A place in a PLC's memory: `DB1.DBX0.0`, `DB1.DBW4`, `MW10`, `M0.1`,
/// `IB0`, `QD4`, `PIW256`, `T5`, `C3`.
///
/// Letters may be English (`I`, `Q`) or German (`E`, `A`, `Z` for a
/// counter), in either case, and a leading `%` as TIA Portal writes it is
/// taken. `start` is the byte offset, or the number of a timer or counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub area: Area,
    pub start: u32,
    /// The bit, 0 to 7, of a [`Size::Bit`] address.
    pub bit: Option<u8>,
    pub size: Size,
}

const EXAMPLES: &str = "such as DB1.DBX0.0, DB1.DBW4, MW10, M0.1, IB0, QD4, PIW256, T5 or C3";

impl Address {
    /// The address `text` names, or why it names none.
    pub fn parse(text: &str) -> Result<Address, String> {
        let trimmed = text.trim();
        let upper = trimmed
            .strip_prefix('%')
            .unwrap_or(trimmed)
            .to_ascii_uppercase();
        let s = upper.as_str();
        if let Some(rest) = s.strip_prefix("DB") {
            let (number, member) = rest.split_once('.').ok_or_else(|| {
                format!("{text:?} names a data block but no place in it, {EXAMPLES}")
            })?;
            let db = number
                .parse::<u16>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("{text:?}: a data block is numbered 1 to 65535"))?;
            let member = member.strip_prefix("DB").ok_or_else(|| {
                format!("{text:?}: a place in a data block is DBX, DBB, DBW or DBD, {EXAMPLES}")
            })?;
            return placed(text, Area::DataBlock(db), member);
        }
        let Some(first) = s.chars().next() else {
            return Err(format!("no address given, {EXAMPLES}"));
        };
        let rest = &s[first.len_utf8()..];
        match first {
            'I' | 'E' => placed(text, Area::Inputs, rest),
            'Q' | 'A' => placed(text, Area::Outputs, rest),
            'M' => placed(text, Area::Flags, rest),
            'P' => {
                let (area, rest) = match rest.chars().next() {
                    Some('I' | 'E') => (Area::PeripheralInputs, &rest[1..]),
                    Some('Q' | 'A') => (Area::PeripheralOutputs, &rest[1..]),
                    _ => {
                        return Err(format!(
                            "{text:?}: peripheral I/O is PI or PQ, such as PIW256"
                        ))
                    }
                };
                let address = placed(text, area, rest)?;
                if address.size == Size::Bit {
                    return Err(format!(
                        "{text:?}: peripheral I/O is read in bytes, words or double words, such as PIB0"
                    ));
                }
                Ok(address)
            }
            'T' => element(text, Area::Timers, rest),
            'C' | 'Z' => element(text, Area::Counters, rest),
            _ => Err(format!("{text:?} is not an S7 address, {EXAMPLES}")),
        }
    }
}

impl FromStr for Address {
    type Err = String;

    fn from_str(s: &str) -> Result<Address, String> {
        Address::parse(s)
    }
}

/// A byte area's place after its letters: `X0.1` or `0.1` for a bit,
/// `B0`, `W0` or `D0`.
fn placed(text: &str, area: Area, rest: &str) -> Result<Address, String> {
    let (size, place) = match rest.chars().next() {
        Some('X') => (Size::Bit, &rest[1..]),
        Some('B') => (Size::Byte, &rest[1..]),
        Some('W') => (Size::Word, &rest[1..]),
        Some('D') => (Size::DWord, &rest[1..]),
        Some(c) if c.is_ascii_digit() => (Size::Bit, rest),
        _ => return Err(format!("{text:?} is not an S7 address, {EXAMPLES}")),
    };
    let (offset, bit) = match place.split_once('.') {
        Some((offset, bit)) => (offset, Some(bit)),
        None => (place, None),
    };
    let start = offset
        .parse::<u32>()
        .ok()
        .filter(|n| *n <= MAX_OFFSET)
        .ok_or_else(|| format!("{text:?}: {offset:?} is not a byte offset"))?;
    let bit = match (size, bit) {
        (Size::Bit, Some(bit)) => Some(
            bit.parse::<u8>()
                .ok()
                .filter(|b| *b <= 7)
                .ok_or_else(|| format!("{text:?}: a bit is 0 to 7"))?,
        ),
        (Size::Bit, None) => {
            return Err(format!(
                "{text:?}: a bit needs its number after a dot, such as {area}{start}.0"
            ))
        }
        (_, Some(_)) => {
            return Err(format!(
                "{text:?}: only a bit address (X) takes a bit number"
            ))
        }
        (_, None) => None,
    };
    if start + size.bytes() - 1 > MAX_OFFSET {
        return Err(format!(
            "{text:?} runs past the last byte S7comm can address"
        ));
    }
    Ok(Address {
        area,
        start,
        bit,
        size,
    })
}

/// A timer's or counter's number.
fn element(text: &str, area: Area, rest: &str) -> Result<Address, String> {
    let what = if area == Area::Timers {
        "timer"
    } else {
        "counter"
    };
    let start = rest
        .parse::<u16>()
        .map_err(|_| format!("{text:?}: a {what} is numbered 0 to 65535"))?;
    Ok(Address {
        area,
        start: u32::from(start),
        bit: None,
        size: Size::Element,
    })
}

#[cfg(test)]
#[path = "address_tests.rs"]
mod tests;
