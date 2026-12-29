//! What a FINS bridge's options say: where the PLC is and which FINS
//! nodes the frames carry.

use serde::Deserialize;
use std::time::Duration;

use fins::{Options, Transport};

/// The options a FINS bridge reads.
pub const OPTIONS: &[&str] = &[
    "transport",
    "network",
    "node",
    "unit",
    "local_node",
    "timeout_ms",
];

/// A PLC, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port`.
    pub addr: String,
    pub options: Options,
}

#[derive(Deserialize)]
struct Given {
    transport: Option<String>,
    network: Option<u8>,
    node: Option<u8>,
    unit: Option<u8>,
    local_node: Option<u8>,
    timeout_ms: Option<u64>,
}

impl Settings {
    /// The settings for the PLC at `addr` (port 9600 unless given).
    pub fn from_options(addr: &str, options: &serde_json::Value) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let g: Given = serde_json::from_value(serde_json::Value::Object(mine))
            .map_err(|e| format!("options: {e}"))?;
        let addr = addr.trim();
        if addr.is_empty() {
            return Err("give the PLC's address, such as 192.168.250.1".into());
        }
        // A bare IPv6 address ends in what looks like a port.
        let bare_v6 = addr.parse::<std::net::Ipv6Addr>().is_ok();
        let has_port = !bare_v6
            && addr
                .rsplit_once(':')
                .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
            && !addr.ends_with(']');
        let addr = if has_port {
            addr.to_string()
        } else if bare_v6 {
            format!("[{addr}]:9600")
        } else {
            format!("{addr}:9600")
        };
        let transport = match g
            .transport
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("udp") => Transport::Udp,
            Some("tcp") => Transport::Tcp,
            Some(other) => return Err(format!("transport {other:?} is udp or tcp")),
        };
        for (name, node) in [("node", g.node), ("local_node", g.local_node)] {
            if node.is_some_and(|n| n == 0 || n == 255) {
                return Err(format!("{name} is a FINS node number, 1 to 254"));
            }
        }
        Ok(Settings {
            addr,
            options: Options {
                transport,
                network: g.network.unwrap_or(0),
                node: g.node,
                unit: g.unit.unwrap_or(0),
                local_node: g.local_node,
                timeout: Duration::from_millis(g.timeout_ms.unwrap_or(3000).max(100)),
            },
        })
    }
}
