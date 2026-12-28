//! Omron PLCs over FINS, on the `fins` crate.
//!
//! `fins` talks to a CS1, CJ1, CJ2, CP1, CP2, NJ or NX CPU at `host` or
//! `host:port` (port 9600 unless given) over FINS/UDP or FINS/TCP. A
//! point's source is its address as CX-Programmer writes it (`D100`,
//! `W10.03`, `0.01`, `H5`, `A448`, `E0_100`, `T5`, `C3`). A word's point is
//! a 16-bit type, or a 32-bit or 64-bit one across two or four words, the
//! low word first, as the CPU holds it; one bit of a word, or a timer's
//! or counter's completion flag, is a bool. A `string` of a given length
//! in bytes runs over as many words, two characters to each, the first in
//! the high byte.
//!
//! Options, beside the common ones: `transport` (`udp` or `tcp`; `udp`),
//! `network`, `node` and `unit` for the PLC (0, from its IP address or
//! the FINS/TCP handshake, 0), `local_node` for this computer, and
//! `timeout_ms` (3000).

mod settings;

use async_trait::async_trait;
use clasp_core::Value;
use fins::{Address, Area, Client, MAX_READ};

use crate::datatype::{Kind, Order};
use crate::driver::DriverError;
use crate::memory::{AreaInfo, Location, Memory, Unit, Written};
pub use settings::{Settings, OPTIONS};

/// An Omron PLC for the gateway.
pub struct FinsDriver {
    settings: Settings,
    client: Option<Client>,
}

/// The planner's number for each area. Timer and counter flags are areas
/// of their own, counted in bits, and the auxiliary area is split where
/// its read-only words end, so a block never mixes them.
const CIO: u32 = 1;
const WORK: u32 = 2;
const HOLDING: u32 = 3;
const AUX_SYSTEM: u32 = 4;
const AUX: u32 = 5;
const DM: u32 = 6;
const EM_CURRENT: u32 = 7;
const TIMER: u32 = 8;
const COUNTER: u32 = 9;
const TIMER_FLAG: u32 = 10;
const COUNTER_FLAG: u32 = 11;
const EM: u32 = 0x10;

/// The first auxiliary word a program may write.
const AUX_WRITABLE: u32 = 448;

fn area_id(address: &Address, flag: bool) -> u32 {
    match (address.area, flag) {
        (Area::Timer, true) => TIMER_FLAG,
        (Area::Counter, true) => COUNTER_FLAG,
        (Area::Cio, _) => CIO,
        (Area::Work, _) => WORK,
        (Area::Holding, _) => HOLDING,
        (Area::Auxiliary, _) if address.word < AUX_WRITABLE => AUX_SYSTEM,
        (Area::Auxiliary, _) => AUX,
        (Area::Dm, _) => DM,
        (Area::EmCurrent, _) => EM_CURRENT,
        (Area::Timer, _) => TIMER,
        (Area::Counter, _) => COUNTER,
        (Area::Em(bank), _) => EM + u32::from(bank),
    }
}

/// The area an id names, and whether it is timer or counter flags.
fn area_of(id: u32) -> (Area, bool) {
    match id {
        CIO => (Area::Cio, false),
        WORK => (Area::Work, false),
        HOLDING => (Area::Holding, false),
        AUX_SYSTEM | AUX => (Area::Auxiliary, false),
        EM_CURRENT => (Area::EmCurrent, false),
        TIMER => (Area::Timer, false),
        COUNTER => (Area::Counter, false),
        TIMER_FLAG => (Area::Timer, true),
        COUNTER_FLAG => (Area::Counter, true),
        id if id >= EM => (Area::Em((id - EM) as u8), false),
        _ => (Area::Dm, false),
    }
}

impl FinsDriver {
    pub fn new(settings: Settings) -> FinsDriver {
        FinsDriver {
            settings,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&mut Client, DriverError> {
        self.client
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// What a failed call means for the driver: a request refused, or a
    /// connection to make again.
    fn failed(&mut self, error: fins::Error) -> DriverError {
        match error {
            refused @ fins::Error::Refused(_) => DriverError::Device(refused.to_string()),
            fins::Error::Invalid(why) => DriverError::Device(why),
            other => {
                self.client = None;
                DriverError::Link(other.to_string())
            }
        }
    }
}

/// The CPU holds a 32-bit value low word first; words come most
/// significant byte first, so the CPU's own layout is a word swap of big
/// endian. A point's `order` is taken from there.
fn native(order: Order) -> Order {
    Order {
        swap_words: !order.swap_words,
        ..order
    }
}

#[async_trait]
impl Memory for FinsDriver {
    fn describe(&self) -> String {
        format!("fins {}", self.settings.addr)
    }

    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String> {
        let address = Address::parse(source)?;
        let flags = address.area.flags();
        match (flags, address.bit, kind) {
            (true, _, Kind::Bool) => {
                return Ok(Location {
                    area: area_id(&address, true),
                    offset: address.word,
                    bit: None,
                })
            }
            (false, Some(_), Kind::Bool) => {}
            (false, Some(_), kind) => {
                return Err(format!(
                    "{source} is one bit: a bool, not a {}",
                    kind.name()
                ))
            }
            (false, None, Kind::Bool) => {
                return Err(format!(
                    "a bool is one bit of a word, such as {source}.00, or a timer's or \
                     counter's flag (T5)"
                ))
            }
            (_, _, kind) if kind.bytes() < 2 => {
                return Err(format!(
                    "{source} holds 16-bit words: int16 or uint16, or a 32-bit type across two"
                ))
            }
            _ => {}
        }
        Ok(Location {
            area: area_id(&address, false),
            offset: address.word,
            bit: address.bit,
        })
    }

    fn default_kind(&self, source: &str) -> Result<Kind, String> {
        let address = Address::parse(source)?;
        Ok(if address.bit.is_some() {
            Kind::Bool
        } else if address.area.flags() {
            // A timer or counter's present value is a BCD or binary count,
            // as the PLC is set: a plain word until the point says.
            Kind::Uint16
        } else {
            Kind::Int16
        })
    }

    fn area(&self, id: u32) -> AreaInfo {
        let (area, flag) = area_of(id);
        AreaInfo {
            name: if flag {
                match area {
                    Area::Timer => "timer completion flags",
                    _ => "counter completion flags",
                }
            } else if id == AUX_SYSTEM {
                "auxiliary area below A448"
            } else {
                area.describe()
            },
            unit: if flag { Unit::Bit } else { Unit::Bytes(2) },
            max_units: MAX_READ,
            readable: true,
            // The flags are the CPU's to set, as are the auxiliary words
            // below A448.
            writable: !flag && id != AUX_SYSTEM,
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

    async fn read(&mut self, id: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError> {
        let (area, flag) = area_of(id);
        let client = self.client()?;
        let result = if flag {
            client
                .read_bits(area, start, 0, count)
                .await
                .map(|bits| bits.into_iter().map(u8::from).collect())
        } else {
            client
                .read_words(area, start, count)
                .await
                .map(|words| words.into_iter().flat_map(u16::to_be_bytes).collect())
        };
        result.map_err(|e| self.failed(e))
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError> {
        let (area, flag) = area_of(at.area);
        if flag {
            return Err(DriverError::Device(
                "a completion flag is the CPU's to set".into(),
            ));
        }
        let client = self.client()?;
        let result = match (data, at.bit) {
            // FINS writes one bit of a word on its own: the other fifteen
            // are left as the program has them.
            (Written::Bit(on), Some(bit)) => client.write_bits(area, at.offset, bit, &[on]).await,
            (Written::Bytes(bytes), None) => {
                let words: Vec<u16> = bytes
                    .chunks(2)
                    .map(|w| u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)]))
                    .collect();
                client.write_words(area, at.offset, &words).await
            }
            _ => return Err(DriverError::Device("a bit is written as a bool".into())),
        };
        result.map_err(|e| self.failed(e))
    }

    fn size(&self, kind: Kind) -> u32 {
        match kind {
            Kind::String(n) => u32::from(n).div_ceil(2) * 2,
            kind => kind.bytes(),
        }
    }

    fn decode(&self, kind: Kind, raw: &[u8], order: Order) -> Result<Value, String> {
        let Kind::String(n) = kind else {
            return kind.decode(raw, native(order));
        };
        let text = &raw[..raw.len().min(usize::from(n))];
        let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
        Ok(Value::String(
            text[..end].iter().map(|b| char::from(*b)).collect(),
        ))
    }

    fn encode(&self, kind: Kind, value: &Value, order: Order) -> Result<(u32, Vec<u8>), String> {
        let Kind::String(n) = kind else {
            return Ok((0, kind.encode(value, native(order))?));
        };
        let Value::String(text) = value else {
            return Err("expects text".into());
        };
        let mut bytes = text
            .chars()
            .map(|c| {
                u8::try_from(u32::from(c))
                    .map_err(|_| format!("{c:?} is not one byte: an Omron string holds bytes"))
            })
            .collect::<Result<Vec<u8>, String>>()?;
        if bytes.len() > usize::from(n) {
            return Err(format!("takes at most {n} characters"));
        }
        bytes.resize(self.size(kind) as usize, 0);
        Ok((0, bytes))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
