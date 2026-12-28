//! Mitsubishi MELSEC PLCs over the MC protocol (SLMP), on the `melsec`
//! crate.
//!
//! `melsec` talks to a Q, L, iQ-R or iQ-F (FX5) CPU, or an Ethernet module,
//! at `host:port`: the port its Ethernet settings open for MC protocol. A
//! point's source is its device as GX Works writes it (`D100`, `M0`, `X1F`,
//! `ZR1200`, `TN5`), and a bit of a word `D100.F`. A bit device's point is a
//! bool; a word device's is a 16-bit type, or a 32-bit or 64-bit one across
//! two or four words, the low word first, as the CPU holds it. A `string`
//! of a given length in bytes runs over as many words, two characters to
//! each, the first in the low byte.
//!
//! Options, beside the common ones: `series` (`q`, `iqr` or `iqf`; `q`),
//! `transport` (`tcp` or `udp`; `tcp`), `frame` (`3e` or `4e`; `3e`),
//! `code` (`binary` or `ascii`; `binary`), `network`, `station` and
//! `module_io` for another station (0, 255, `03FF`), and `timeout_ms`
//! (3000).

mod settings;

use async_trait::async_trait;
use clasp_core::Value;
use melsec::{Address, Client, Device, MAX_BITS, MAX_WORDS};

use crate::datatype::{Kind, Order};
use crate::driver::DriverError;
use crate::memory::{AreaInfo, Location, Memory, Unit, Written};
pub use settings::{Settings, OPTIONS};

/// A MELSEC PLC for the gateway.
pub struct MelsecDriver {
    settings: Settings,
    client: Option<Client>,
}

impl MelsecDriver {
    pub fn new(settings: Settings) -> MelsecDriver {
        MelsecDriver {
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
    fn failed(&mut self, error: melsec::Error) -> DriverError {
        match error {
            refused @ melsec::Error::Refused(_) => DriverError::Device(refused.to_string()),
            melsec::Error::Invalid(why) => DriverError::Device(why),
            other => {
                self.client = None;
                DriverError::Link(other.to_string())
            }
        }
    }
}

fn device_at(area: u32) -> Device {
    Device::from_code(area as u16).unwrap_or(Device::D)
}

/// The CPU holds a 32-bit value low word first; the planner hands words
/// over most significant byte first, so the CPU's own layout is a word
/// swap of big endian. A point's `order` is taken from there.
fn native(order: Order) -> Order {
    Order {
        swap_words: !order.swap_words,
        ..order
    }
}

/// Swap the two bytes of each word: between the words as the planner has
/// them and characters in the CPU's order.
fn swap_pairs(bytes: &mut [u8]) {
    for pair in bytes.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
}

#[async_trait]
impl Memory for MelsecDriver {
    fn describe(&self) -> String {
        format!("melsec {}", self.settings.addr)
    }

    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String> {
        let address = Address::parse(source, self.settings.options.series)?;
        let device = address.device;
        match (device.is_bit(), address.bit, kind) {
            (true, _, Kind::Bool) => {}
            (true, _, kind) => {
                return Err(format!(
                    "{source} is a bit ({}): a bool, not a {}",
                    device.describe(),
                    kind.name()
                ))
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
                    "a bool is a bit device (M0, X1F) or one bit of a word, such as {source}.0"
                ))
            }
            (false, None, kind) if kind.bytes() < 2 => {
                return Err(format!(
                    "{source} holds 16-bit words: int16 or uint16, or a 32-bit type across two"
                ))
            }
            _ => {}
        }
        Ok(Location {
            area: u32::from(device.code()),
            offset: address.number,
            bit: address.bit,
        })
    }

    fn default_kind(&self, source: &str) -> Result<Kind, String> {
        let address = Address::parse(source, self.settings.options.series)?;
        Ok(if address.device.is_bit() || address.bit.is_some() {
            Kind::Bool
        } else {
            Kind::Int16
        })
    }

    fn area(&self, area: u32) -> AreaInfo {
        let device = device_at(area);
        let bit = device.is_bit();
        AreaInfo {
            name: device.describe(),
            unit: if bit { Unit::Bit } else { Unit::Bytes(2) },
            max_units: if bit { MAX_BITS } else { MAX_WORDS },
            readable: true,
            // Inputs come from the field: a write is overwritten at the
            // next scan.
            writable: !matches!(device, Device::X | Device::DX),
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
        let device = device_at(area);
        let client = self.client()?;
        let result = if device.is_bit() {
            client
                .read_bits(device, start, count)
                .await
                .map(|bits| bits.into_iter().map(u8::from).collect())
        } else {
            client
                .read_words(device, start, count)
                .await
                .map(|words| words.into_iter().flat_map(u16::to_be_bytes).collect())
        };
        result.map_err(|e| self.failed(e))
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError> {
        let device = device_at(at.area);
        let client = self.client()?;
        let result = match (data, at.bit) {
            (Written::Bit(on), None) if device.is_bit() => {
                client.write_bits(device, at.offset, &[on]).await
            }
            (Written::Bit(on), Some(bit)) => {
                // MC protocol has no write of one bit of a word: read the
                // word, set the bit, write it back.
                match client.read_words(device, at.offset, 1).await {
                    Ok(words) => {
                        let mask = 1u16 << bit;
                        let word = if on {
                            words[0] | mask
                        } else {
                            words[0] & !mask
                        };
                        client.write_words(device, at.offset, &[word]).await
                    }
                    Err(e) => Err(e),
                }
            }
            (Written::Bytes(bytes), None) if !device.is_bit() => {
                let words: Vec<u16> = bytes
                    .chunks(2)
                    .map(|w| u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)]))
                    .collect();
                client.write_words(device, at.offset, &words).await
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
        let mut text = raw.to_vec();
        swap_pairs(&mut text);
        text.truncate(usize::from(n));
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
                    .map_err(|_| format!("{c:?} is not one byte: a MELSEC string holds bytes"))
            })
            .collect::<Result<Vec<u8>, String>>()?;
        if bytes.len() > usize::from(n) {
            return Err(format!("takes at most {n} characters"));
        }
        bytes.resize(self.size(kind) as usize, 0);
        swap_pairs(&mut bytes);
        Ok((0, bytes))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
