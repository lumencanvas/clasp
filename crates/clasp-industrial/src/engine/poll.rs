//! Reading a poll group: each block once, each point decoded from it.
//!
//! A merged block the device refuses (Modbus answers "illegal data
//! address" for a whole read when one register in it is missing) is split
//! for good into one read per point, so only the missing point goes bad.

use clasp_core::Value;
use std::sync::Arc;
use std::time::Instant;
use tracing::info;

use super::Engine;
use crate::driver::{DriverError, Unit};
use crate::plan::Block;

impl Engine {
    pub(super) async fn poll_group(&mut self, group: usize) -> Result<(), DriverError> {
        let started = Instant::now();
        let mut index = 0;
        while index < self.plans[group].len() {
            let block = self.plans[group][index].clone();
            match self.driver.read(block.area, block.start, block.count).await {
                Ok(bytes) => {
                    self.decode(&block, &bytes);
                    index += 1;
                }
                Err(DriverError::Device(why)) if block.points.len() > 1 => {
                    info!(
                        "{}: a read of {} points was refused ({why}); reading them one by one",
                        self.status.target,
                        block.points.len()
                    );
                    // The split blocks are read next, from where it was.
                    let alone = self.split(&block);
                    self.plans[group].splice(index..=index, alone);
                }
                Err(DriverError::Device(why)) => {
                    self.status.errors += 1;
                    for (point, _) in &block.points {
                        self.mark_bad(*point, Some(why.clone()));
                    }
                    index += 1;
                }
                Err(link) => return Err(link),
            }
        }
        let interval = self.device.groups[group].interval;
        let now = Instant::now();
        self.status.polls += 1;
        self.status.poll_ms = now.duration_since(started).as_millis() as u64;
        self.due[group] += interval;
        if self.due[group] <= now {
            self.status.overruns += 1;
            self.due[group] = now + interval;
        }
        Ok(())
    }

    /// One block for each point of `block`.
    fn split(&self, block: &Block) -> Vec<Block> {
        block
            .points
            .iter()
            .map(|(point, offset)| {
                let p = &self.device.points[*point];
                let units = self.driver.area(block.area).units(p.kind, p.location.bit);
                Block {
                    area: block.area,
                    start: block.start + offset,
                    count: units,
                    points: vec![(*point, 0)],
                }
            })
            .collect()
    }

    /// Each point's value from what `block` read, published if it changed.
    fn decode(&mut self, block: &Block, bytes: &[u8]) {
        let area = self.driver.area(block.area);
        let device = Arc::clone(&self.device);
        for (index, offset) in &block.points {
            let point = &device.points[*index];
            let units = area.units(point.kind, point.location.bit);
            let from = area.bytes(*offset);
            let to = from + area.bytes(units);
            let Some(raw) = bytes.get(from..to) else {
                self.mark_bad(*index, Some("the device sent too little".into()));
                continue;
            };
            let decoded = match (area.unit, point.location.bit) {
                (Unit::Bytes(_), Some(bit)) => {
                    let word = if point.order.swap_bytes {
                        u16::from_le_bytes([raw[0], raw[1]])
                    } else {
                        u16::from_be_bytes([raw[0], raw[1]])
                    };
                    Ok(Value::Bool(word >> bit & 1 == 1))
                }
                _ => point.kind.decode(raw, point.order),
            };
            match decoded {
                Ok(raw) => {
                    let value = point.from_raw(raw);
                    self.mark_bad(*index, None);
                    if point.changed(self.values[*index].as_ref(), &value) {
                        self.values[*index] = Some(value.clone());
                        self.publish(point.address.clone(), value);
                    }
                }
                Err(why) => self.mark_bad(*index, Some(why)),
            }
        }
    }

    /// Note why point `index` is bad (or that it is good again), publishing
    /// its quality when that changes.
    pub(super) fn mark_bad(&mut self, index: usize, why: Option<String>) {
        if self.bad[index] == why {
            return;
        }
        let point = &self.device.points[index];
        match &why {
            Some(why) => info!("{}: {} is bad: {why}", self.status.target, point.name),
            None => info!("{}: {} is good again", self.status.target, point.name),
        }
        let address = self.device.quality_address(point);
        self.publish(address, why.clone().map_or(Value::Null, Value::String));
        self.bad[index] = why;
        self.status.bad = self.bad.iter().filter(|b| b.is_some()).count();
    }
}
