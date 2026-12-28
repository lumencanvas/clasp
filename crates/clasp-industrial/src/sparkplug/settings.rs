//! What a Sparkplug gateway is told: how to reach the broker, and for each
//! role what it listens to or publishes as.

use serde_json::Value as Json;

pub use crate::mqtt::Connection;
use crate::mqtt::{names, Options};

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

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
