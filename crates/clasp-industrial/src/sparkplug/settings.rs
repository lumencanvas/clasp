//! What a Sparkplug gateway is told: how to reach the broker, and for each
//! role what it listens to or publishes as.

use clasp_bridge::factory::{mqtt_broker, MqttBroker};
use rumqttc::MqttOptions;
use serde_json::{Map, Value as Json};
use std::time::Duration;

use super::names;

/// The options a Sparkplug host gateway takes.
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

/// The options a Sparkplug edge node takes.
pub const EDGE_OPTIONS: &[&str] = &[
    "namespace",
    "group",
    "node",
    "primary_host",
    "writes",
    "username",
    "password",
    "client_id",
    "keep_alive",
    "tls_ca",
];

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

/// A host gateway's settings: the broker, and what to listen to.
#[derive(Clone, Debug)]
pub struct Settings {
    pub connection: Connection,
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
        let o = Options::new(options, OPTIONS)?;
        let own = own(id);
        let groups = match o.map.get("group") {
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
        let host_id = o.text("host_id")?.unwrap_or_else(|| format!("clasp-{own}"));
        names::check_id("host_id", &host_id)?;
        Ok(Settings {
            connection: o.connection(&own, addr)?,
            groups,
            host_id,
            namespace: o.namespace("/sparkplug")?,
            writes: o.flag("writes", false)?,
            rebirth: o.flag("rebirth", true)?,
        })
    }

    /// The broker's URL.
    pub fn broker_url(&self) -> String {
        self.connection.broker_url()
    }

    /// The broker as the status says it.
    pub fn target(&self) -> String {
        format!("sparkplug {}", self.broker_url())
    }
}

/// An edge node's settings: the broker, and the node the params go out as.
#[derive(Clone, Debug)]
pub struct EdgeSettings {
    pub connection: Connection,
    /// The Sparkplug group id.
    pub group: String,
    /// The edge node id.
    pub node: String,
    /// A host to wait for before the node is born, as Sparkplug's primary
    /// host application.
    pub primary_host: Option<String>,
    /// The params published.
    pub namespace: String,
    /// Commands from a host write to the router.
    pub writes: bool,
}

impl EdgeSettings {
    /// Settings for the edge node `id` on the broker at `addr`.
    pub fn from_options(id: &str, addr: &str, options: &Json) -> Result<EdgeSettings, String> {
        let o = Options::new(options, EDGE_OPTIONS)?;
        let own = own(id);
        let group = o.text("group")?.unwrap_or_else(|| "CLASP".into());
        names::check_id("group", &group)?;
        let node = o.text("node")?.unwrap_or_else(|| own.clone());
        names::check_id("node", &node)?;
        let primary_host = o.text("primary_host")?;
        if let Some(host) = &primary_host {
            names::check_id("primary_host", host)?;
        }
        Ok(EdgeSettings {
            connection: o.connection(&own, addr)?,
            group,
            node,
            primary_host,
            namespace: o.namespace("/edge")?,
            writes: o.flag("writes", false)?,
        })
    }

    /// The broker's URL.
    pub fn broker_url(&self) -> String {
        self.connection.broker_url()
    }

    /// The node and broker as the status says them.
    pub fn target(&self) -> String {
        format!(
            "sparkplug edge {}/{} on {}",
            self.group,
            self.node,
            self.broker_url()
        )
    }
}

/// The gateway's own name, made safe for ids.
fn own(id: &str) -> String {
    names::segment(if id.is_empty() { "sparkplug" } else { id })
}

/// A bridge's options, read as one role takes them.
struct Options {
    map: Map<String, Json>,
}

impl Options {
    fn new(options: &Json, allowed: &[&str]) -> Result<Options, String> {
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

    fn text(&self, key: &str) -> Result<Option<String>, String> {
        match self.map.get(key) {
            None | Some(Json::Null) => Ok(None),
            Some(Json::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Json::String(s)) => Ok(Some(s.trim().to_string())),
            Some(other) => Err(format!("{key} must be text, not {other}")),
        }
    }

    fn flag(&self, key: &str, default: bool) -> Result<bool, String> {
        match self.map.get(key) {
            None | Some(Json::Null) => Ok(default),
            Some(Json::Bool(b)) => Ok(*b),
            Some(other) => Err(format!("{key} must be true or false, not {other}")),
        }
    }

    fn namespace(&self, default: &str) -> Result<String, String> {
        crate::config::namespace(self.map.get("namespace").and_then(Json::as_str), default)
    }

    fn connection(&self, own: &str, addr: &str) -> Result<Connection, String> {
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

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
