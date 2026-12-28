//! Writes to the device, and values the router held from before.
//!
//! A write goes through only to a point that is written, on a device whose
//! writes are on, armed first when the point asks for it, and with a value
//! the point takes. Anything else is refused, said in the log, counted in
//! the status, and the device's value put back where the write landed (see
//! [`super::put_back`]).
//!
//! A write that waited longer than [`LATE`] for the device (a connect, a
//! slow poll, a file being downloaded) is refused, not applied late: a
//! breaker an operator meant to close a minute ago may not be one they
//! still mean to close. An arm counts from when it was sent.

use clasp_core::Value;
use std::time::Instant;
use tracing::info;

use super::Engine;
use crate::driver::DriverError;

/// How long a write may wait for the device before it is refused.
pub(crate) const LATE: std::time::Duration = std::time::Duration::from_secs(5);

impl Engine {
    pub(super) async fn write(
        &mut self,
        address: &str,
        value: Value,
        at: Instant,
    ) -> Result<(), DriverError> {
        if let Some(&index) = self.by_arm.get(address) {
            let arming = matches!(value, Value::Bool(true))
                || value.as_f64().is_some_and(|n| n.is_finite() && n != 0.0);
            self.armed[index] = arming.then_some(at);
            return Ok(());
        }
        let Some(&index) = self.by_address.get(address) else {
            return Ok(());
        };
        let waited = at.elapsed();
        if waited > LATE {
            let why = format!(
                "it waited {:.1} s for the device, longer than {} s, so it was not sent late",
                waited.as_secs_f64(),
                LATE.as_secs()
            );
            self.refused(index, value, why).await;
            return Ok(());
        }
        let raw = match self.check(index, &value) {
            Ok(raw) => raw,
            Err(why) => {
                self.refused(index, value, why).await;
                return Ok(());
            }
        };
        self.armed[index] = None;
        match self.driver.write(index, &raw).await {
            Ok(()) => {
                let point = &self.device.points[index];
                info!("{}: wrote {} = {:?}", self.status.target, point.name, value);
                self.status.wrote(&point.name, &value, None);
                if point.access.readable() {
                    // Read it back soon (or take what the device sends),
                    // and publish what the device holds even if that is
                    // what was there before.
                    self.values[index] = None;
                    if !self.driver.pushes() {
                        self.due[point.group] = Instant::now();
                    }
                } else {
                    self.values[index] = Some(value);
                }
                Ok(())
            }
            Err(DriverError::Device(why)) => {
                self.refused(index, value, why).await;
                Ok(())
            }
            Err(DriverError::Link(why)) => {
                self.refused(index, value, why.clone()).await;
                Err(DriverError::Link(why))
            }
        }
    }

    /// The raw value to write for `value` at point `index`, or why not.
    fn check(&self, index: usize, value: &Value) -> Result<Value, String> {
        let point = &self.device.points[index];
        if !point.access.writable() {
            return Err("the point is read only".into());
        }
        if !self.device.writes {
            return Err("writes are off for this device".into());
        }
        if let Some(window) = point.arm {
            let armed = self.armed[index].is_some_and(|at| at.elapsed() <= window);
            if !armed {
                return Err(format!(
                    "arm it first: set {} to true, then write within {} s",
                    self.device.arm_address(point),
                    window.as_secs_f64()
                ));
            }
        }
        point.to_raw(value)
    }

    /// A write while the device is not connected.
    pub(super) async fn refuse_unconnected(&mut self, address: &str, value: Value) {
        if let Some(&index) = self.by_address.get(address) {
            self.refused(index, value, "the device is not connected".into())
                .await;
        }
    }

    /// A value the router held from before: a point's that differs from
    /// the device is put right; a quality reason left from an earlier run
    /// is taken as published, so the next good read clears it.
    pub(super) fn held(&mut self, address: &str, value: &Value) {
        if let Some(&index) = self.by_address.get(address) {
            if let Some(ours) = &self.values[index] {
                if ours != value {
                    let ours = ours.clone();
                    self.publish(address.to_string(), ours);
                }
            }
            return;
        }
        let Some(name) = address
            .strip_prefix(&self.device.namespace)
            .and_then(|rest| rest.strip_prefix("/_quality/"))
        else {
            return;
        };
        if let Some(index) = self.device.points.iter().position(|p| p.name == name) {
            if self.bad[index].is_none() {
                if let Value::String(why) = value {
                    self.bad[index] = Some(why.clone());
                    if self.values[index].is_some() {
                        // Already read and good: clear it now.
                        self.mark_bad(index, None);
                    }
                }
            }
        }
    }
}
