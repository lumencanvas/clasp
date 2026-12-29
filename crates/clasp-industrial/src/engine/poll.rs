//! Readings in: a poll group read on time, or what the device sent, each
//! point scaled, checked against its deadband and published when it
//! changed, and its quality noted.

use std::sync::Arc;
use std::time::Instant;
use tracing::info;

use super::Engine;
use crate::driver::{DriverError, Reading};

impl Engine {
    pub(super) async fn poll_group(&mut self, group: usize) -> Result<(), DriverError> {
        let started = Instant::now();
        let mut readings = Vec::new();
        let result = self.driver.poll(group, &mut readings).await;
        // What was read before a link failure still counts.
        self.apply(readings);
        result?;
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

    /// Each reading's point published if its value changed enough, and
    /// its quality noted.
    pub(super) fn apply(&mut self, readings: Vec<(usize, Reading)>) {
        let device = Arc::clone(&self.device);
        for (index, reading) in readings {
            let Some(point) = device.points.get(index) else {
                continue;
            };
            let raw = match reading {
                Reading::Good(raw) => {
                    self.mark_bad(index, None);
                    raw
                }
                Reading::Uncertain(raw, why) => {
                    self.mark(index, Some(why), true);
                    raw
                }
                Reading::Bad(why) => {
                    self.status.errors += 1;
                    self.mark_bad(index, Some(why));
                    continue;
                }
            };
            let value = point.from_raw(raw);
            if point.changed(self.values[index].as_ref(), &value) {
                self.values[index] = Some(value.clone());
                self.publish(point.address.clone(), value);
            }
        }
    }

    /// Note why point `index` is bad (or that it is good again), publishing
    /// its quality when that changes.
    pub(super) fn mark_bad(&mut self, index: usize, why: Option<String>) {
        self.mark(index, why, false);
    }

    /// Note why point `index` is bad, or (`doubt`) why its value, which
    /// is published, is in doubt; or that it is good again. Its quality is
    /// published when the reason changes, and the status counts each kind.
    pub(super) fn mark(&mut self, index: usize, why: Option<String>, doubt: bool) {
        let doubt = doubt && why.is_some();
        if self.bad[index] == why && self.doubt[index] == doubt {
            return;
        }
        let point = &self.device.points[index];
        match (&why, doubt) {
            (Some(why), true) => {
                info!("{}: {} is uncertain: {why}", self.status.target, point.name)
            }
            (Some(why), false) => info!("{}: {} is bad: {why}", self.status.target, point.name),
            (None, _) => info!("{}: {} is good again", self.status.target, point.name),
        }
        if self.bad[index] != why {
            let address = self.device.quality_address(point);
            self.publish(
                address,
                why.clone()
                    .map_or(clasp_core::Value::Null, clasp_core::Value::String),
            );
        }
        self.bad[index] = why;
        self.doubt[index] = doubt;
        let points = &self.device.points;
        self.status.bad = (0..points.len())
            .filter(|&i| self.bad[i].is_some() && !self.doubt[i])
            .count();
        self.status.doubtful = (0..points.len())
            .filter(|&i| self.doubt[i])
            .map(|i| points[i].name.clone())
            .collect();
    }
}
