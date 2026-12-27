//! A memory protocol as a driver: each poll group's points read in planned
//! blocks, each value decoded from its block, and writes encoded.
//!
//! A merged block the device refuses (Modbus answers "illegal data
//! address" for a whole read when one register in it is missing) is split
//! for good into one read per point, so only the missing point goes bad.

use async_trait::async_trait;
use clasp_core::Value;
use tracing::info;

use super::plan::{self, Block, Placed};
use super::{Location, Memory, Planning, Unit, Written};
use crate::config::Device;
use crate::datatype::{Kind, Order};
use crate::driver::{Driver, DriverError, Reading};

/// Where one point is and how it is laid out.
#[derive(Clone, Copy, Debug)]
struct Spot {
    location: Location,
    kind: Kind,
    order: Order,
}

/// A [`Memory`] protocol made a [`Driver`] for one device.
pub struct MemoryDriver<M> {
    memory: M,
    spots: Vec<Spot>,
    /// The blocks of each poll group.
    plans: Vec<Vec<Block>>,
}

impl<M: Memory> MemoryDriver<M> {
    /// A driver for `device`'s points through `memory`. Fails only when a
    /// point does not place, which [`Device::build`] with the same
    /// protocol has already ruled out.
    pub fn new(memory: M, device: &Device, planning: Planning) -> Result<Self, String> {
        let spots = device
            .points
            .iter()
            .map(|point| {
                let kind = point
                    .kind
                    .ok_or_else(|| format!("point {:?}: no type", point.name))?;
                let location = memory
                    .locate(&point.source, kind)
                    .map_err(|e| format!("point {:?}: {e}", point.name))?;
                Ok(Spot {
                    location,
                    kind,
                    order: point.order,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let plans = (0..device.groups.len())
            .map(|g| {
                let placed: Vec<Placed> = device
                    .points
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.group == g && p.access.readable())
                    .map(|(index, _)| {
                        let spot = spots[index];
                        Placed {
                            index,
                            location: spot.location,
                            units: memory
                                .area(spot.location.area)
                                .units(spot.kind, spot.location.bit),
                        }
                    })
                    .collect();
                plan::plan(
                    &placed,
                    |area| memory.area(area),
                    planning.max_gap,
                    planning.max_block,
                )
            })
            .collect();
        Ok(MemoryDriver {
            memory,
            spots,
            plans,
        })
    }

    /// One block for each point of `block`.
    fn split(&self, block: &Block) -> Vec<Block> {
        block
            .points
            .iter()
            .map(|(point, offset)| {
                let spot = self.spots[*point];
                let units = self
                    .memory
                    .area(block.area)
                    .units(spot.kind, spot.location.bit);
                Block {
                    area: block.area,
                    start: block.start + offset,
                    count: units,
                    points: vec![(*point, 0)],
                }
            })
            .collect()
    }

    /// Each point's reading from what `block` read.
    fn decode(&self, block: &Block, bytes: &[u8], out: &mut Vec<(usize, Reading)>) {
        let area = self.memory.area(block.area);
        for (index, offset) in &block.points {
            let spot = self.spots[*index];
            let units = area.units(spot.kind, spot.location.bit);
            let from = area.bytes(*offset);
            let to = from + area.bytes(units);
            let Some(raw) = bytes.get(from..to) else {
                out.push((*index, Reading::Bad("the device sent too little".into())));
                continue;
            };
            let decoded = match (area.unit, spot.location.bit) {
                (Unit::Bytes(_), Some(bit)) => {
                    let word = if spot.order.swap_bytes {
                        u16::from_le_bytes([raw[0], raw[1]])
                    } else {
                        u16::from_be_bytes([raw[0], raw[1]])
                    };
                    Ok(Value::Bool(word >> bit & 1 == 1))
                }
                _ => spot.kind.decode(raw, spot.order),
            };
            out.push((
                *index,
                match decoded {
                    Ok(value) => Reading::Good(value),
                    Err(why) => Reading::Bad(why),
                },
            ));
        }
    }
}

#[async_trait]
impl<M: Memory> Driver for MemoryDriver<M> {
    fn describe(&self) -> String {
        self.memory.describe()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.memory.connect().await
    }

    async fn disconnect(&mut self) {
        self.memory.disconnect().await
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let mut index = 0;
        while index < self.plans[group].len() {
            let block = self.plans[group][index].clone();
            match self.memory.read(block.area, block.start, block.count).await {
                Ok(bytes) => {
                    self.decode(&block, &bytes, out);
                    index += 1;
                }
                Err(DriverError::Device(why)) if block.points.len() > 1 => {
                    info!(
                        "{}: a read of {} points was refused ({why}); reading them one by one",
                        self.memory.describe(),
                        block.points.len()
                    );
                    // The split blocks are read next, from where it was.
                    let alone = self.split(&block);
                    self.plans[group].splice(index..=index, alone);
                }
                Err(DriverError::Device(why)) => {
                    for (point, _) in &block.points {
                        out.push((*point, Reading::Bad(why.clone())));
                    }
                    index += 1;
                }
                Err(link) => return Err(link),
            }
        }
        Ok(())
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let spot = self.spots[index];
        let area = self.memory.area(spot.location.area);
        let bytes;
        let data = if area.unit == Unit::Bit || spot.location.bit.is_some() {
            Written::Bit(match raw {
                Value::Bool(on) => *on,
                Value::Int(n) => *n != 0,
                _ => return Err(DriverError::Device("expects true or false".into())),
            })
        } else {
            bytes = spot
                .kind
                .encode(raw, spot.order)
                .map_err(DriverError::Device)?;
            Written::Bytes(&bytes)
        };
        self.memory.write(&spot.location, data).await
    }
}
