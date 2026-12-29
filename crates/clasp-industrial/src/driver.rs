//! What a protocol gives the gateway: typed readings of a device's points,
//! polled or sent by the device, and writes of one point.
//!
//! Protocols that address memory in areas (Modbus, S7, SLMP, FINS) are
//! written against [`Memory`](crate::memory::Memory) instead, and
//! [`MemoryDriver`](crate::memory::MemoryDriver) turns one into a driver
//! with block planning, decoding and encoding shared. Protocols whose
//! points are typed tags (OPC UA, Logix, ADS, BACnet) implement [`Driver`]
//! themselves.

use async_trait::async_trait;
use clasp_core::Value;

use crate::datatype::Kind;
use crate::point::{Access, PointConfig};

/// A point's value as the device gave it, before scaling.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Good(Value),
    /// A value the device is not sure of, and why (OPC UA's uncertain
    /// status). It is published, and so is the reason.
    Uncertain(Value, String),
    /// No value, and why.
    Bad(String),
}

/// Why a read or write failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DriverError {
    /// The connection is gone or not answering: the gateway reconnects.
    #[error("{0}")]
    Link(String),
    /// The device refused (a Modbus exception, a bad OPC UA status): the
    /// connection is fine, the points involved are bad, a write is
    /// refused.
    #[error("{0}")]
    Device(String),
}

/// How a protocol reads a point's `source`, checked when the device is
/// built so a mistake is reported before anything connects.
pub trait Sources {
    /// Check `point` (its source, and anything else the protocol cares
    /// about) given the kind its `type` names and its access. Gives the
    /// point's kind: the one given, the protocol's default for the source,
    /// or none when the device says it at run time (a typed protocol and a
    /// point without a `type`).
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String>;
}

/// A protocol, as the gateway uses it. A driver is made for one device and
/// knows its points by their index in [`Device::points`](crate::Device).
#[async_trait]
pub trait Driver: Send + 'static {
    /// What is being talked to, for the status and logs, such as
    /// `modbus 10.0.0.5:502 unit 1`.
    fn describe(&self) -> String;

    /// Connect, or connect again after a [`DriverError::Link`].
    async fn connect(&mut self) -> Result<(), DriverError>;

    async fn disconnect(&mut self);

    /// Whether the device sends changes itself (a subscription), so the
    /// gateway waits on [`changes`](Driver::changes) instead of polling.
    fn pushes(&self) -> bool {
        false
    }

    /// Read the readable points of poll group `group`, putting each one's
    /// reading in `out` with its index.
    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError>;

    /// Wait for changes the device sends and put them in `out`. It must be
    /// cancel safe: the gateway drops it to take a write. A driver that
    /// does not push never returns.
    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        let _ = out;
        std::future::pending().await
    }

    /// What the driver counts beside polls and writes (messages lost or
    /// refused on the way), which rides along in the status.
    fn counters(&self) -> Vec<(&'static str, Value)> {
        Vec::new()
    }

    /// Events to send (an IED's log entries), each at an address under
    /// the namespace, such as `_log/lcb01`: taken at every flush.
    fn events(&mut self) -> Vec<(String, Value)> {
        Vec::new()
    }

    /// Write `raw`, checked against the point's range and unscaled, to
    /// point `index`. A value the point cannot hold is a
    /// [`DriverError::Device`], refused as if the device refused it.
    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError>;
}
