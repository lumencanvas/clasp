//! What the MQTT gateways share: how to reach the broker, the options
//! that say so, and names made into address segments.

use clasp_bridge::factory::{mqtt_broker, MqttBroker};
use rumqttc::MqttOptions;
use serde_json::{Map, Value as Json};
use std::time::Duration;

#[cfg(any(feature = "mqtt-profiles", feature = "opcua-pubsub"))]
pub(crate) mod link;
pub(crate) mod names;

/// The largest MQTT packet sent or taken, births included.
const MOST_PACKET: usize = 16 << 20;

/// How to reach the broker.
#[derive(Clone, Debug)]
pub struct Connection {
    pub broker: MqttBroker,
    /// The CA certificates to trust for a TLS broker, as PEM.
    pub tls_ca: Option<Vec<u8>>,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub keep_alive: Duration,
}

impl Connection {
    /// The broker's URL.
    pub fn broker_url(&self) -> String {
        let scheme = if self.broker.tls { "mqtts" } else { "mqtt" };
        format!("{scheme}://{}:{}", self.broker.host, self.broker.port)
    }

    /// The MQTT client's options.
    pub fn mqtt_options(&self) -> clasp_bridge::Result<MqttOptions> {
        let mut options = MqttOptions::new(&self.client_id, &self.broker.host, self.broker.port);
        options.set_keep_alive(self.keep_alive);
        // rumqttc's default of 10 KiB is less than a birth from an edge
        // node with a few hundred metrics.
        options.set_max_packet_size(MOST_PACKET, MOST_PACKET);
        if let Some(user) = &self.username {
            options.set_credentials(user, self.password.as_deref().unwrap_or(""));
        }
        if self.broker.tls {
            options.set_transport(clasp_bridge::mqtt::tls_transport_for(self.tls_ca.clone())?);
        }
        Ok(options)
    }
}

/// A bridge's options, read as one role takes them.
pub(crate) struct Options {
    pub(crate) map: Map<String, Json>,
}

impl Options {
    pub(crate) fn new(options: &Json, allowed: &[&str]) -> Result<Options, String> {
        let map = match options {
            Json::Object(map) => map.clone(),
            Json::Null => Map::new(),
            _ => return Err("options must be an object".into()),
        };
        if let Some(unknown) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(format!("{unknown:?} is not an option of this bridge"));
        }
        Ok(Options { map })
    }

    pub(crate) fn text(&self, key: &str) -> Result<Option<String>, String> {
        match self.map.get(key) {
            None | Some(Json::Null) => Ok(None),
            Some(Json::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Json::String(s)) => Ok(Some(s.trim().to_string())),
            Some(other) => Err(format!("{key} must be text, not {other}")),
        }
    }

    pub(crate) fn flag(&self, key: &str, default: bool) -> Result<bool, String> {
        match self.map.get(key) {
            None | Some(Json::Null) => Ok(default),
            Some(Json::Bool(b)) => Ok(*b),
            Some(other) => Err(format!("{key} must be true or false, not {other}")),
        }
    }

    pub(crate) fn namespace(&self, default: &str) -> Result<String, String> {
        crate::config::namespace(self.map.get("namespace").and_then(Json::as_str), default)
    }

    pub(crate) fn connection(&self, own: &str, addr: &str) -> Result<Connection, String> {
        let broker = mqtt_broker(addr).map_err(|e| e.to_string())?;
        let tls_ca = match self.text("tls_ca")? {
            None => None,
            Some(_) if !broker.tls => {
                return Err("tls_ca needs a TLS broker address (mqtts://host)".into())
            }
            Some(path) => Some(
                std::fs::read(&path).map_err(|e| format!("cannot read tls_ca file {path}: {e}"))?,
            ),
        };
        let keep_alive = match self.map.get("keep_alive") {
            None | Some(Json::Null) => 30,
            Some(n) => n
                .as_u64()
                .filter(|n| (5..=3600).contains(n))
                .ok_or("keep_alive must be 5 to 3600 seconds")?,
        };
        Ok(Connection {
            broker,
            tls_ca,
            client_id: self
                .text("client_id")?
                .unwrap_or_else(|| format!("clasp-{own}")),
            username: self.text("username")?,
            password: self.text("password")?,
            keep_alive: Duration::from_secs(keep_alive),
        })
    }
}
