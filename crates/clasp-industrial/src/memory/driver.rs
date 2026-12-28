//! A memory protocol as a driver: each poll group's points read in planned
//! blocks, each value decoded from its block, and writes encoded.
//!
//! A merged block the device refuses (Modbus answers "illegal data
//! address" for a whole read when one register in it is missing) is split
//! for good into one read per point, so only the missing point goes bad.
//! A group's blocks go to [`Memory::read_many`] together, so a protocol
//! that carries several reads in one request (S7) does.

use async_trait::async_trait;
use clasp_core::Value;
use tracing::info;

use super::plan::{self, Block, Placed};
use super::{Location, Memory, Planning, Span, Unit, Written};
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
                                .units(memory.size(spot.kind), spot.location.bit),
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
                    .units(self.memory.size(spot.kind), spot.location.bit);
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
            let units = area.units(self.memory.size(spot.kind), spot.location.bit);
            let from = area.bytes(*offset);
            let to = from + area.bytes(units);
            let Some(raw) = bytes.get(from..to) else {
                out.push((*index, Reading::Bad("the device sent too little".into())));
                continue;
            };
            let decoded = match (area.unit, spot.location.bit) {
                (Unit::Bytes(1), Some(bit)) => Ok(Value::Bool(raw[0] >> bit & 1 == 1)),
                (Unit::Bytes(_), Some(bit)) => {
                    let word = if spot.order.swap_bytes {
                        u16::from_le_bytes([raw[0], raw[1]])
                    } else {
                        u16::from_be_bytes([raw[0], raw[1]])
                    };
                    Ok(Value::Bool(word >> bit & 1 == 1))
                }
                _ => self.memory.decode(spot.kind, raw, spot.order),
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
        // Blocks read, kept as they are, and the blocks of this round: the
        // plan, then the ones split from a block refused.
        let mut kept: Vec<Block> = Vec::with_capacity(self.plans[group].len());
        let mut round = std::mem::take(&mut self.plans[group]);
        while !round.is_empty() {
            let spans: Vec<Span> = round
                .iter()
                .map(|b| Span {
                    area: b.area,
                    start: b.start,
                    count: b.count,
                })
                .collect();
            let reads = match self.memory.read_many(&spans).await {
                Ok(reads) if reads.len() == round.len() => reads,
                failed => {
                    kept.append(&mut round);
                    self.plans[group] = kept;
                    return Err(match failed {
                        Err(link) => link,
                        Ok(reads) => DriverError::Link(format!(
                            "{} reads came back for {}",
                            reads.len(),
                            spans.len()
                        )),
                    });
                }
            };
            let mut next = Vec::new();
            let mut blocks = round.into_iter();
            for read in reads {
                let Some(block) = blocks.next() else { break };
                match read {
                    Ok(bytes) => {
                        self.decode(&block, &bytes, out);
                        kept.push(block);
                    }
                    Err(DriverError::Device(why)) if block.points.len() > 1 => {
                        info!(
                            "{}: a read of {} points was refused ({why}); reading them one by one",
                            self.memory.describe(),
                            block.points.len()
                        );
                        next.extend(self.split(&block));
                    }
                    Err(DriverError::Device(why)) => {
                        for (point, _) in &block.points {
                            out.push((*point, Reading::Bad(why.clone())));
                        }
                        kept.push(block);
                    }
                    Err(link) => {
                        kept.push(block);
                        kept.extend(blocks);
                        kept.append(&mut next);
                        self.plans[group] = kept;
                        return Err(link);
                    }
                }
            }
            round = next;
        }
        self.plans[group] = kept;
        Ok(())
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let spot = self.spots[index];
        let area = self.memory.area(spot.location.area);
        if area.unit == Unit::Bit || spot.location.bit.is_some() {
            let on = match raw {
                Value::Bool(on) => *on,
                Value::Int(n) => *n != 0,
                _ => return Err(DriverError::Device("expects true or false".into())),
            };
            // A word read with its bytes swapped numbers its bits from the
            // other byte (see the read above): the bit written must be the
            // one read.
            let mut at = spot.location;
            if let (Unit::Bytes(2), Some(bit), true) = (area.unit, at.bit, spot.order.swap_bytes) {
                at.bit = Some(bit ^ 8);
            }
            return self.memory.write(&at, Written::Bit(on)).await;
        }
        let (skip, bytes) = self
            .memory
            .encode(spot.kind, raw, spot.order)
            .map_err(DriverError::Device)?;
        let at = Location {
            offset: spot.location.offset + skip,
            ..spot.location
        };
        self.memory.write(&at, Written::Bytes(&bytes)).await
    }
}
