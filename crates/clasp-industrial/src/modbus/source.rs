//! Where a point is on a Modbus device, as tools write it.
//!
//! Two spellings are taken:
//!
//! - Modicon numbers, counted from 1: `00001` to `09999` coils, `10001`
//!   discrete inputs, `30001` input registers, `40001` holding registers,
//!   and six digits (`400001` to `465536`) for the whole range.
//! - A prefix and an address counted from 0, as the protocol sends it:
//!   `coil:0`, `di:0`, `ir:0`, `hr:0` (or `0x:`, `1x:`, `3x:`, `4x:`, and
//!   the long names). The address may be hex, `hr:0x10`.
//!
//! A register may name one bit, `40001.3` or `hr:0.15`, for a bool. A
//! suffix `@2` reads unit 2 instead of the device's own, for a gateway
//! with several devices behind it.

/// The four Modbus tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Coils = 0,
    DiscreteInputs = 1,
    InputRegisters = 3,
    HoldingRegisters = 4,
}

impl Table {
    pub fn from_code(code: u32) -> Option<Table> {
        match code {
            0 => Some(Table::Coils),
            1 => Some(Table::DiscreteInputs),
            3 => Some(Table::InputRegisters),
            4 => Some(Table::HoldingRegisters),
            _ => None,
        }
    }

    pub fn is_bits(self) -> bool {
        matches!(self, Table::Coils | Table::DiscreteInputs)
    }
}

/// A parsed source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub unit: Option<u8>,
    pub table: Table,
    /// From 0, as sent on the wire.
    pub address: u16,
    pub bit: Option<u8>,
}

const EXAMPLES: &str = "such as 40001, 400001, hr:0, coil:5 or 40001.3@2";

pub fn parse(source: &str) -> Result<Source, String> {
    let text = source.trim();
    let (text, unit) = match text.rsplit_once('@') {
        Some((rest, unit)) => {
            let unit = unit
                .trim()
                .parse::<u8>()
                .map_err(|_| format!("unit {unit:?} in {source:?} is not 0 to 255"))?;
            (rest.trim(), Some(unit))
        }
        None => (text, None),
    };
    let (table, address, bit) = match text.split_once(':') {
        Some((prefix, rest)) => {
            let table = match prefix.trim().to_ascii_lowercase().as_str() {
                "coil" | "coils" | "co" | "c" | "0x" => Table::Coils,
                "di" | "discrete" | "discrete-input" | "discrete-inputs" | "1x" => {
                    Table::DiscreteInputs
                }
                "ir" | "input-register" | "input-registers" | "3x" => Table::InputRegisters,
                "hr" | "holding" | "holding-register" | "holding-registers" | "4x" => {
                    Table::HoldingRegisters
                }
                other => {
                    return Err(format!(
                        "{other:?} is not a Modbus table (coil, di, ir or hr), {EXAMPLES}"
                    ))
                }
            };
            let (number, bit) = split_bit(rest.trim());
            let address = number_at(number).ok_or_else(|| {
                format!("{source:?}: {number:?} is not an address from 0 to 65535")
            })?;
            (table, address, bit)
        }
        None => {
            let (digits, bit) = split_bit(text);
            if !(digits.len() == 5 || digits.len() == 6)
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(format!("{source:?} is not a Modbus address, {EXAMPLES}"));
            }
            let table = match digits.as_bytes()[0] {
                b'0' => Table::Coils,
                b'1' => Table::DiscreteInputs,
                b'3' => Table::InputRegisters,
                b'4' => Table::HoldingRegisters,
                _ => {
                    return Err(format!(
                        "{source:?} starts with no Modbus table (0, 1, 3 or 4)"
                    ))
                }
            };
            let n: u32 = digits[1..].parse().unwrap_or(0);
            let top = if digits.len() == 5 { 9_999 } else { 65_536 };
            if n == 0 || n > top {
                return Err(format!(
                    "{source:?}: a Modicon number counts from 1, up to {top}"
                ));
            }
            (table, (n - 1) as u16, bit)
        }
    };
    let bit = match bit {
        None => None,
        Some(_) if table.is_bits() => {
            return Err(format!("{source:?}: only a register has bits to pick"))
        }
        Some(b) => match b.parse::<u8>() {
            Ok(b) if b <= 15 => Some(b),
            _ => return Err(format!("{source:?}: a register's bit is 0 to 15")),
        },
    };
    Ok(Source {
        unit,
        table,
        address,
        bit,
    })
}

fn split_bit(text: &str) -> (&str, Option<&str>) {
    match text.split_once('.') {
        Some((number, bit)) => (number.trim(), Some(bit.trim())),
        None => (text, None),
    }
}

fn number_at(text: &str) -> Option<u16> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u16::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(table: Table, address: u16) -> Source {
        Source {
            unit: None,
            table,
            address,
            bit: None,
        }
    }

    #[test]
    fn modicon_numbers_count_from_one() {
        assert_eq!(parse("40001"), Ok(at(Table::HoldingRegisters, 0)));
        assert_eq!(parse("30010"), Ok(at(Table::InputRegisters, 9)));
        assert_eq!(parse("00001"), Ok(at(Table::Coils, 0)));
        assert_eq!(parse("10002"), Ok(at(Table::DiscreteInputs, 1)));
        assert_eq!(parse("465536"), Ok(at(Table::HoldingRegisters, 65535)));
        assert!(parse("40000").is_err());
        assert!(parse("20001").is_err());
        assert!(parse("4001").is_err(), "four digits are ambiguous");
    }

    #[test]
    fn prefixes_count_from_zero() {
        assert_eq!(parse("hr:0"), Ok(at(Table::HoldingRegisters, 0)));
        assert_eq!(parse("HR:0x10"), Ok(at(Table::HoldingRegisters, 16)));
        assert_eq!(parse("coil:5"), Ok(at(Table::Coils, 5)));
        assert_eq!(parse("3x:7"), Ok(at(Table::InputRegisters, 7)));
        assert!(parse("input:1").is_err(), "input alone is ambiguous");
        assert!(parse("hr:70000").is_err());
    }

    #[test]
    fn bits_and_units() {
        assert_eq!(
            parse("40001.3@2"),
            Ok(Source {
                unit: Some(2),
                table: Table::HoldingRegisters,
                address: 0,
                bit: Some(3)
            })
        );
        assert_eq!(parse("ir:4.15").unwrap().bit, Some(15));
        assert!(parse("hr:0.16").is_err());
        assert!(parse("coil:1.2").is_err());
        assert!(parse("40001@300").is_err());
    }
}
