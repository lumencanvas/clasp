//! Sparkplug B: the edge nodes on an MQTT broker as params.
//!
//! As a host application (it publishes its STATE as `host_id`), the
//! gateway turns each node's and device's metrics, as their BIRTH gives
//! them, into params under the namespace:
//!
//! - `<namespace>/<group>/<node>/<metric>` for a node's own metrics;
//! - `<namespace>/<group>/<node>/<device>/<metric>` for a device's.
//!
//! A metric's `/` folders become address segments; characters an address
//! segment does not take become `_`. Types, units, ranges and descriptions
//! come from the BIRTH (`engUnit`, `engLow`, `engHigh`, `Documentation`),
//! and are announced. A DEATH, or losing the broker, marks the metrics
//! `offline` in `<namespace>/_quality/...`; a BIRTH clears that.
//!
//! As an edge node ([`SparkplugEdge`]), it does the reverse: the params
//! under its namespace are the metrics of one node, born with their types
//! and sent as DATA when they change, and a host's commands write them.
//!
//! The Sparkplug state machine (sequence numbers, reordering, asking a node
//! to rebirth when the host has missed something) is srad's. The MQTT
//! connection is rumqttc's MQTT 3.1.1 client, which every Sparkplug broker
//! speaks.

mod edge;
mod host;
pub mod mqtt;
mod names;
mod settings;
mod store;
mod value;

pub use edge::SparkplugEdge;
pub use host::SparkplugHost;
pub use settings::{Connection, EdgeSettings, Settings, EDGE_OPTIONS, OPTIONS};
