//! Sparkplug B: the edge nodes on an MQTT broker as params.
//!
//! The gateway is a Sparkplug host application (it publishes its STATE as
//! `host_id`). Each node's and device's metrics, as their BIRTH gives
//! them, become params under the namespace:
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
//! The Sparkplug state machine (sequence numbers, reordering, asking a node
//! to rebirth when the host has missed something) is srad's. The MQTT
//! connection is rumqttc's MQTT 3.1.1 client, which every Sparkplug broker
//! speaks.

mod host;
pub mod mqtt;
mod names;
mod store;
mod value;

pub use host::SparkplugHost;

/// The largest MQTT packet sent or taken, births included.
const MOST_PACKET: usize = 16 << 20;

use clasp_bridge::factory::{mqtt_broker, MqttBroker};
use serde_json::Value as Json;
use std::time::Duration;

/// The options a Sparkplug gateway takes.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "group",
    "host_id",
    "writes",
    "rebirth",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
];

/// How to reach the broker, and what to listen to.
#[derive(Clone, Debug)]
pub struct Settings {
    pub broker: MqttBroker,
    /// The CA certificates to trust for a TLS broker, as PEM.
    pub tls_ca: Option<Vec<u8>>,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub keep_alive: Duration,
    /// The Sparkplug groups listened to; all when empty.
    pub groups: Vec<String>,
    /// The host id this gateway's STATE is published as.
    pub host_id: String,
    pub namespace: String,
    pub writes: bool,
    /// Ask a node to rebirth when the gateway has missed something.
    pub rebirth: bool,
}

impl Settings {
    /// Settings for the gateway `id` on the broker at `addr`.
    pub fn from_options(id: &str, addr: &str, options: &Json) -> Result<Settings, String> {
        let empty = serde_json::Map::new();
        let map = match options {
            Json::Object(map) => map,
            Json::Null => &empty,
            _ => return Err("options must be an object".into()),
        };
        if let Some(unknown) = map.keys().find(|k| !OPTIONS.contains(&k.as_str())) {
            return Err(format!("{unknown:?} is not an option of this bridge"));
        }
        let text = |key: &str| -> Result<Option<String>, String> {
            match map.get(key) {
                None | Some(Json::Null) => Ok(None),
                Some(Json::String(s)) if s.trim().is_empty() => Ok(None),
                Some(Json::String(s)) => Ok(Some(s.trim().to_string())),
                Some(other) => Err(format!("{key} must be text, not {other}")),
            }
        };
        let flag = |key: &str, default: bool| -> Result<bool, String> {
            match map.get(key) {
                None | Some(Json::Null) => Ok(default),
                Some(Json::Bool(b)) => Ok(*b),
                Some(other) => Err(format!("{key} must be true or false, not {other}")),
            }
        };
        let broker = mqtt_broker(addr).map_err(|e| e.to_string())?;
        let tls_ca = match text("tls_ca")? {
            None => None,
            Some(_) if !broker.tls => {
                return Err("tls_ca needs a TLS broker address (mqtts://host)".into())
            }
            Some(path) => Some(
                std::fs::read(&path).map_err(|e| format!("cannot read tls_ca file {path}: {e}"))?,
            ),
        };
        let groups = match map.get("group") {
            None | Some(Json::Null) => vec![],
            Some(Json::String(s)) => vec![s.clone()],
            Some(Json::Array(list)) => list
                .iter()
                .map(|g| g.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .ok_or("group must be a group id or a list of them")?,
            Some(other) => return Err(format!("group must be a group id or a list, not {other}")),
        };
        for group in &groups {
            names::check_id("group", group)?;
        }
        let keep_alive = match map.get("keep_alive") {
            None | Some(Json::Null) => 30,
            Some(n) => n
                .as_u64()
                .filter(|n| (5..=3600).contains(n))
                .ok_or("keep_alive must be 5 to 3600 seconds")?,
        };
        let own = names::segment(if id.is_empty() { "sparkplug" } else { id });
        let host_id = text("host_id")?.unwrap_or_else(|| format!("clasp-{own}"));
        names::check_id("host_id", &host_id)?;
        Ok(Settings {
            broker,
            tls_ca,
            client_id: text("client_id")?.unwrap_or_else(|| format!("clasp-{own}")),
            username: text("username")?,
            password: text("password")?,
            keep_alive: Duration::from_secs(keep_alive),
            groups,
            host_id,
            namespace: crate::config::namespace(
                map.get("namespace").and_then(Json::as_str),
                "/sparkplug",
            )?,
            writes: flag("writes", false)?,
            rebirth: flag("rebirth", true)?,
        })
    }

    /// The broker's URL.
    pub fn broker_url(&self) -> String {
        let scheme = if self.broker.tls { "mqtts" } else { "mqtt" };
        format!("{scheme}://{}:{}", self.broker.host, self.broker.port)
    }

    /// The broker as the status says it.
    pub fn target(&self) -> String {
        format!("sparkplug {}", self.broker_url())
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
