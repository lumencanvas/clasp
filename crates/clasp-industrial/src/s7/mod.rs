//! Siemens S7 PLCs over S7comm (PUT/GET), on the `s7comm` crate.
//!
//! `s7` talks to a CPU at `host` or `host:port` (102 unless given). A
//! point's source is its S7 address as STEP 7 and TIA Portal write it
//! (`DB1.DBD4`, `M0.1`, `IW2`, `PQW256`, `T5`), and its type what the PLC
//! holds there. The address's size letter and the type agree: `DBW` for a
//! 16-bit `int`, `DBD` for a `real` or `dint`, `DBB` for a `byte`, and
//! for a `string`, an `lreal` or a 64-bit integer the byte it starts at.
//! A `string` is an S7 STRING of the length given (its two length bytes
//! come first and are taken care of).
//!
//! Options, beside the common ones: `rack` (0) and `slot` (1, as an
//! S7-1200 or S7-1500 is; 2 for an S7-300), `connection` (`pg`, `op` or
//! `basic`; `pg`), or `local_tsap` and `remote_tsap` instead for a LOGO!
//! or S7-200 (`"01.00"` or `"0x0100"`), and `timeout_ms` (3000).

mod settings;

use async_trait::async_trait;
use clasp_core::Value;
use s7comm::{Address, Area, Client, Size, MAX_OFFSET};

use crate::datatype::{Kind, Order};
use crate::driver::DriverError;
use crate::memory::{AreaInfo, Location, Memory, Span, Unit, Written};
pub use settings::{Settings, OPTIONS};

/// The most bytes one read of an area takes: what a 240-byte PDU, the
/// smallest S7 CPUs agree to, carries in one item, so a block is never
/// torn across two requests.
const MOST_BYTES: u32 = 222;

/// The longest S7 STRING.
const MOST_CHARACTERS: u16 = 254;

/// An S7 CPU for the gateway.
pub struct S7Driver {
    settings: Settings,
    client: Option<Client>,
}

impl S7Driver {
    pub fn new(settings: Settings) -> S7Driver {
        S7Driver {
            settings,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&mut Client, DriverError> {
        self.client
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// What a failed call means for the driver: an item refused, or a
    /// connection to make again.
    fn failed(&mut self, error: s7comm::Error) -> DriverError {
        match error {
            s7comm::Error::Item(refused) => DriverError::Device(refused.to_string()),
            s7comm::Error::Invalid(why) => DriverError::Device(why),
            other => {
                self.client = None;
                DriverError::Link(other.to_string())
            }
        }
    }
}

/// Each area's number in a [`Location`].
fn number(area: Area) -> u32 {
    match area {
        Area::Inputs => 1,
        Area::Outputs => 2,
        Area::Flags => 3,
        Area::PeripheralInputs => 4,
        Area::PeripheralOutputs => 5,
        Area::Timers => 6,
        Area::Counters => 7,
        Area::DataBlock(n) => 0x1_0000 | u32::from(n),
    }
}

fn area_at(number: u32) -> Area {
    match number {
        1 => Area::Inputs,
        2 => Area::Outputs,
        4 => Area::PeripheralInputs,
        5 => Area::PeripheralOutputs,
        6 => Area::Timers,
        7 => Area::Counters,
        n if n & 0x1_0000 != 0 => Area::DataBlock(n as u16),
        _ => Area::Flags,
    }
}

/// `address` written with another size letter: `DB1.DBD4`, `MW10`.
fn spelled(address: &Address, letter: char) -> String {
    match address.area {
        Area::DataBlock(n) => format!("DB{n}.DB{letter}{}", address.start),
        area => format!("{area}{letter}{}", address.start),
    }
}

#[async_trait]
impl Memory for S7Driver {
    fn describe(&self) -> String {
        format!("s7 {}", self.settings.addr)
    }

    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String> {
        let address = Address::parse(source)?;
        let size = self.size(kind);
        match (address.size, kind) {
            (Size::Bit, Kind::Bool) => {}
            (Size::Bit, kind) => {
                return Err(format!("{source} is a bit: a bool, not a {}", kind.name()))
            }
            (_, Kind::Bool) => {
                return Err(format!(
                    "a bool is one bit, such as {}.0",
                    spelled(&address, 'X')
                ))
            }
            (Size::Element, kind) if size != 2 => {
                return Err(format!(
                    "a timer or counter is one word: int16, uint16 or bcd16, not {}",
                    kind.name()
                ))
            }
            (Size::Element, _) => {}
            (_, Kind::String(n)) if n > MOST_CHARACTERS => {
                return Err(format!(
                    "an S7 STRING holds at most {MOST_CHARACTERS} characters"
                ))
            }
            (size_letter, kind) if size > 4 => {
                if size_letter != Size::Byte {
                    return Err(format!(
                        "a {} starts at a byte: {}",
                        kind.name(),
                        spelled(&address, 'B')
                    ));
                }
            }
            (size_letter, kind) if size_letter.bytes() != size => {
                let letter = match size {
                    1 => 'B',
                    2 => 'W',
                    _ => 'D',
                };
                return Err(format!(
                    "{source} is {} byte(s) and a {} takes {size}: {}",
                    size_letter.bytes(),
                    kind.name(),
                    spelled(&address, letter)
                ));
            }
            _ => {}
        }
        if address.area.unit() == 1 && address.start + size - 1 > MAX_OFFSET {
            return Err(format!(
                "a {} at {source} runs past the last byte",
                kind.name()
            ));
        }
        Ok(Location {
            area: number(address.area),
            offset: address.start,
            bit: address.bit,
        })
    }

    fn default_kind(&self, source: &str) -> Result<Kind, String> {
        Ok(match Address::parse(source)?.size {
            Size::Bit => Kind::Bool,
            Size::Byte => Kind::Uint8,
            Size::Word | Size::Element => Kind::Uint16,
            Size::DWord => Kind::Uint32,
        })
    }

    fn area(&self, area: u32) -> AreaInfo {
        let area = area_at(area);
        let unit = area.unit();
        AreaInfo {
            name: area.name(),
            unit: Unit::Bytes(unit as u8),
            max_units: MOST_BYTES / unit,
            readable: area != Area::PeripheralOutputs,
            writable: !matches!(area, Area::Inputs | Area::PeripheralInputs),
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.client = None;
        let client = Client::connect(self.settings.addr.as_str(), self.settings.options)
            .await
            .map_err(|e| DriverError::Link(format!("{}: {e}", self.settings.addr)))?;
        self.client = Some(client);
        Ok(())
    }

    async fn disconnect(&mut self) {
        self.client = None;
    }

    async fn read(&mut self, area: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError> {
        let span = Span { area, start, count };
        self.read_many(&[span]).await?.pop().expect("one read")
    }

    async fn read_many(
        &mut self,
        spans: &[Span],
    ) -> Result<Vec<Result<Vec<u8>, DriverError>>, DriverError> {
        let reads: Vec<s7comm::Read> = spans
            .iter()
            .map(|span| s7comm::Read {
                area: area_at(span.area),
                start: span.start,
                len: span.count,
            })
            .collect();
        let result = self.client()?.read(&reads).await;
        match result {
            Ok(answers) => Ok(answers
                .into_iter()
                .map(|answer| answer.map_err(|refused| DriverError::Device(refused.to_string())))
                .collect()),
            Err(e) => Err(self.failed(e)),
        }
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError> {
        let area = area_at(at.area);
        let client = self.client()?;
        let result = match (data, at.bit) {
            (Written::Bit(on), Some(bit)) => client.write_bit(area, at.offset, bit, on).await,
            (Written::Bytes(bytes), None) => client.write_area(area, at.offset, bytes).await,
            _ => return Err(DriverError::Device("a bit is written as a bool".into())),
        };
        result.map_err(|e| self.failed(e))
    }

    fn size(&self, kind: Kind) -> u32 {
        match kind {
            Kind::String(n) => u32::from(n) + 2,
            kind => kind.bytes(),
        }
    }

    /// An S7 STRING is its longest length, its length, then its
    /// characters, one byte each.
    fn decode(&self, kind: Kind, raw: &[u8], order: Order) -> Result<Value, String> {
        let Kind::String(n) = kind else {
            return kind.decode(raw, order);
        };
        let [most, len, ref text @ ..] = *raw else {
            return Err("the PLC sent too little".into());
        };
        if u16::from(most) != n {
            return Err(format!(
                "the PLC's STRING holds up to {most} characters, not {n}: give the length {most}"
            ));
        }
        let len = usize::from(len.min(most)).min(text.len());
        Ok(Value::String(
            text[..len].iter().map(|b| char::from(*b)).collect(),
        ))
    }

    /// A STRING is written from its length on: its longest length is the
    /// PLC's and stays.
    fn encode(&self, kind: Kind, value: &Value, order: Order) -> Result<(u32, Vec<u8>), String> {
        let Kind::String(n) = kind else {
            return Ok((0, kind.encode(value, order)?));
        };
        let Value::String(text) = value else {
            return Err("expects text".into());
        };
        let bytes = text
            .chars()
            .map(|c| {
                u8::try_from(u32::from(c)).map_err(|_| {
                    format!("{c:?} is not one byte: an S7 STRING holds one byte for each character")
                })
            })
            .collect::<Result<Vec<u8>, String>>()?;
        if bytes.len() > usize::from(n) {
            return Err(format!("takes at most {n} characters"));
        }
        let mut out = Vec::with_capacity(bytes.len() + 1);
        out.push(bytes.len() as u8);
        out.extend_from_slice(&bytes);
        Ok((1, out))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
