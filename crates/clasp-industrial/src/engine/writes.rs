//! Writes to the device, and values the router held from before.
//!
//! A write goes through only to a point that is written, on a device whose
//! writes are on, armed first when the point asks for it, and with a value
//! the point takes. Anything else is refused, said in the log, counted in
//! the status, and the device's value put back where the write landed.

use clasp_bridge::BridgeEvent;
use clasp_core::Value;
use std::time::Instant;
use tracing::{info, warn};

use super::Engine;
use crate::driver::{DriverError, Unit, Written};

impl Engine {
    pub(super) async fn write(&mut self, address: &str, value: Value) -> Result<(), DriverError> {
        if let Some(&index) = self.by_arm.get(address) {
            let arming =
                matches!(value, Value::Bool(true)) || value.as_f64().is_some_and(|n| n != 0.0);
            self.armed[index] = arming.then(Instant::now);
            return Ok(());
        }
        let Some(&index) = self.by_address.get(address) else {
            return Ok(());
        };
        let data = match self.check(index, &value) {
            Ok(data) => data,
            Err(why) => {
                self.refuse(index, value, why).await;
                return Ok(());
            }
        };
        self.armed[index] = None;
        let point = &self.device.points[index];
        let at = point.location;
        let written = match &data {
            Data::Bit(on) => Written::Bit(*on),
            Data::Bytes(bytes) => Written::Bytes(bytes),
        };
        match self.driver.write(&at, written).await {
            Ok(()) => {
                let point = &self.device.points[index];
                info!("{}: wrote {} = {:?}", self.status.target, point.name, value);
                self.status.wrote(&point.name, &value, None);
                if point.access.readable() {
                    // Read it back soon, and publish what the device holds
                    // even if that is what was there before.
                    self.values[index] = None;
                    self.due[point.group] = Instant::now();
                } else {
                    self.values[index] = Some(value);
                }
                Ok(())
            }
            Err(DriverError::Device(why)) => {
                self.refuse(index, value, why).await;
                Ok(())
            }
            Err(DriverError::Link(why)) => {
                self.refuse(index, value, why.clone()).await;
                Err(DriverError::Link(why))
            }
        }
    }

    /// What to write for `value` at point `index`, or why not.
    fn check(&self, index: usize, value: &Value) -> Result<Data, String> {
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
        let raw = point.to_raw(value)?;
        let area = self.driver.area(point.location.area);
        if area.unit == Unit::Bit || point.location.bit.is_some() {
            return match raw {
                Value::Bool(on) => Ok(Data::Bit(on)),
                Value::Int(n) => Ok(Data::Bit(n != 0)),
                _ => Err("expects true or false".into()),
            };
        }
        Ok(Data::Bytes(point.kind.encode(&raw, point.order)?))
    }

    async fn refuse(&mut self, index: usize, value: Value, why: String) {
        let point = &self.device.points[index];
        warn!(
            "{}: write to {} refused: {why}",
            self.status.target, point.name
        );
        self.status.wrote(&point.name, &value, Some(why.clone()));
        let text = format!("write to {} refused: {why}", point.name);
        let address = point.address.clone();
        let back = self.values[index].clone().unwrap_or(Value::Null);
        self.publish(address, back);
        // The value goes back before the error is reported.
        self.flush().await;
        self.event(BridgeEvent::Error(text)).await;
    }

    /// A write while the device is not connected.
    pub(super) async fn refuse_unconnected(&mut self, address: &str, value: Value) {
        if let Some(&index) = self.by_address.get(address) {
            self.refuse(index, value, "the device is not connected".into())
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

/// A checked write.
enum Data {
    Bit(bool),
    Bytes(Vec<u8>),
}
