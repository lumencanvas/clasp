//! A device in memory for tests, with failures on demand.
//!
//! Sources: `b:N` a writable bit, `i:N` a read-only bit, `w:N` (or
//! `w:N.B` for one bit) a writable word, `r:N` a read-only word.

use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::datatype::Kind;
use crate::driver::DriverError;
use crate::memory::{AreaInfo, Location, Memory, Unit, Written};

#[derive(Default)]
pub(crate) struct FakeDevice {
    /// Bits by (area, offset).
    pub bits: Mutex<HashMap<(u32, u32), bool>>,
    /// Words by (area, offset).
    pub words: Mutex<HashMap<(u32, u32), u16>>,
    /// Reads touching these refuse, as Modbus exception 2.
    pub missing: Mutex<HashSet<(u32, u32)>>,
    /// The link is down: connects and reads fail.
    pub down: AtomicBool,
    pub reads: AtomicU32,
    /// How long a connect takes, in milliseconds.
    pub connect_ms: AtomicU32,
    pub writes: Mutex<Vec<(Location, Vec<u8>)>>,
}

impl FakeDevice {
    pub fn word(&self, area: u32, offset: u32, value: u16) {
        self.words.lock().unwrap().insert((area, offset), value);
    }

    pub fn memory(self: &Arc<Self>) -> FakeDriver {
        FakeDriver {
            device: Arc::clone(self),
            connected: false,
        }
    }
}

pub(crate) struct FakeDriver {
    device: Arc<FakeDevice>,
    connected: bool,
}

pub(crate) fn driver() -> FakeDriver {
    FakeDriver {
        device: Arc::new(FakeDevice::default()),
        connected: false,
    }
}

#[async_trait]
impl Memory for FakeDriver {
    fn describe(&self) -> String {
        "fake device".into()
    }

    fn locate(&self, source: &str, kind: Kind) -> Result<Location, String> {
        let (table, rest) = source.split_once(':').ok_or("no table")?;
        let (offset, bit) = match rest.split_once('.') {
            Some((o, b)) => (o, Some(b.parse::<u8>().map_err(|_| "bad bit")?)),
            None => (rest, None),
        };
        let offset: u32 = offset.parse().map_err(|_| "bad offset")?;
        let area = match table {
            "b" => 0,
            "i" => 1,
            "r" => 3,
            "w" => 4,
            _ => return Err("no such table".into()),
        };
        if (area < 2 || bit.is_some()) && kind != Kind::Bool {
            return Err(format!("{source} holds a bool"));
        }
        Ok(Location { area, offset, bit })
    }

    fn default_kind(&self, source: &str) -> Result<Kind, String> {
        let location = self.locate(source, Kind::Bool)?;
        Ok(if location.area < 2 || location.bit.is_some() {
            Kind::Bool
        } else {
            Kind::Uint16
        })
    }

    fn area(&self, area: u32) -> AreaInfo {
        let (name, bits, writable) = match area {
            0 => ("bits", true, true),
            1 => ("input bits", true, false),
            3 => ("input words", false, false),
            _ => ("words", false, true),
        };
        AreaInfo {
            name,
            unit: if bits { Unit::Bit } else { Unit::Bytes(2) },
            max_units: if bits { 100 } else { 10 },
            readable: true,
            writable,
        }
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let wait = self.device.connect_ms.load(Ordering::SeqCst);
        if wait > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(u64::from(wait))).await;
        }
        if self.device.down.load(Ordering::SeqCst) {
            return Err(DriverError::Link("refused".into()));
        }
        self.connected = true;
        Ok(())
    }

    async fn disconnect(&mut self) {
        self.connected = false;
    }

    async fn read(&mut self, area: u32, start: u32, count: u32) -> Result<Vec<u8>, DriverError> {
        if !self.connected || self.device.down.load(Ordering::SeqCst) {
            return Err(DriverError::Link("the link dropped".into()));
        }
        self.device.reads.fetch_add(1, Ordering::SeqCst);
        let missing = self.device.missing.lock().unwrap();
        if (start..start + count).any(|o| missing.contains(&(area, o))) {
            return Err(DriverError::Device(
                "exception 2: illegal data address".into(),
            ));
        }
        if area < 2 {
            let bits = self.device.bits.lock().unwrap();
            return Ok((start..start + count)
                .map(|o| u8::from(*bits.get(&(area, o)).unwrap_or(&false)))
                .collect());
        }
        let words = self.device.words.lock().unwrap();
        Ok((start..start + count)
            .flat_map(|o| words.get(&(area, o)).copied().unwrap_or(0).to_be_bytes())
            .collect())
    }

    async fn write(&mut self, at: &Location, data: Written<'_>) -> Result<(), DriverError> {
        if !self.connected || self.device.down.load(Ordering::SeqCst) {
            return Err(DriverError::Link("the link dropped".into()));
        }
        match data {
            Written::Bit(on) if at.area < 2 => {
                self.device
                    .bits
                    .lock()
                    .unwrap()
                    .insert((at.area, at.offset), on);
                self.device
                    .writes
                    .lock()
                    .unwrap()
                    .push((*at, vec![u8::from(on)]));
            }
            Written::Bit(on) => {
                let bit = at.bit.unwrap_or(0);
                let mut words = self.device.words.lock().unwrap();
                let word = words.entry((at.area, at.offset)).or_insert(0);
                *word = if on {
                    *word | 1 << bit
                } else {
                    *word & !(1 << bit)
                };
                self.device
                    .writes
                    .lock()
                    .unwrap()
                    .push((*at, vec![u8::from(on)]));
            }
            Written::Bytes(bytes) => {
                let mut words = self.device.words.lock().unwrap();
                for (i, pair) in bytes.chunks(2).enumerate() {
                    words.insert(
                        (at.area, at.offset + i as u32),
                        u16::from_be_bytes([pair[0], pair[1]]),
                    );
                }
                self.device
                    .writes
                    .lock()
                    .unwrap()
                    .push((*at, bytes.to_vec()));
            }
        }
        Ok(())
    }
}
