//! How a KNX gateway reaches the bus: a tunnel through an IP interface
//! (UDP or TCP), or routing on the multicast group of IP routers.

use serde::Deserialize;
use serde_json::Value as Json;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

/// The options a KNX gateway takes besides the common ones.
pub const OPTIONS: &[&str] = &[
    "connection",
    "individual_address",
    "local_ip",
    "timeout_ms",
    "read_on_start",
    "read_gap_ms",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    /// KNXnet/IP tunnelling over UDP: one client of an IP interface.
    Tunnel,
    /// Tunnelling over TCP, as KNX IP interfaces from 2018 on offer.
    Tcp,
    /// KNXnet/IP routing: every telegram on the multicast group.
    Routing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub connection: Connection,
    /// The interface or router, for a tunnel: `host:port`, looked up when
    /// connecting.
    pub gateway: Option<String>,
    /// The network interface routing uses.
    pub interface: Option<Ipv4Addr>,
    pub local_ip: Option<IpAddr>,
    /// The gateway's own address on the bus: a tunnel is given one by the
    /// interface; routing sends as this.
    pub individual_address: String,
    pub timeout: Duration,
    /// Ask for every readable point's value once connected.
    pub read_on_start: bool,
    /// The wait between two of those reads, so the bus is not flooded.
    pub read_gap: Duration,
}

#[derive(Deserialize)]
struct Given {
    connection: Option<String>,
    individual_address: Option<String>,
    local_ip: Option<String>,
    timeout_ms: Option<u64>,
    read_on_start: Option<bool>,
    read_gap_ms: Option<u64>,
}

impl Settings {
    pub fn from_options(addr: &str, options: &Json) -> Result<Settings, String> {
        let mut own = serde_json::Map::new();
        if let Json::Object(map) = options {
            for key in OPTIONS {
                if let Some(v) = map.get(*key) {
                    own.insert(key.to_string(), v.clone());
                }
            }
        }
        let g: Given =
            serde_json::from_value(Json::Object(own)).map_err(|e| format!("options: {e}"))?;
        let connection = match g.connection.as_deref().map(str::trim) {
            None | Some("") | Some("tunnel") | Some("udp") => Connection::Tunnel,
            Some("tcp") => Connection::Tcp,
            Some("routing") => Connection::Routing,
            Some(other) => {
                return Err(format!(
                    "connection {other:?} is tunnel (the default), tcp or routing"
                ))
            }
        };
        let addr = addr.trim();
        let (gateway, interface) = match connection {
            Connection::Routing => {
                let interface = match addr {
                    "" | "0.0.0.0" | "224.0.23.12" => None,
                    ip => Some(ip.parse::<Ipv4Addr>().map_err(|_| {
                        format!("for routing, the address is this computer's IPv4 interface, not {ip:?}")
                    })?),
                };
                (None, interface)
            }
            _ => (Some(gateway(addr)?), None),
        };
        let individual_address = g
            .individual_address
            .unwrap_or_else(|| "15.15.250".to_string());
        let parts: Vec<u16> = individual_address
            .split('.')
            .map(|n| n.trim().parse::<u16>())
            .collect::<Result<_, _>>()
            .map_err(|_| format!("individual_address {individual_address:?} is area.line.device, such as 1.1.250"))?;
        if !matches!(parts[..], [a, l, d] if a <= 15 && l <= 15 && d <= 255) {
            return Err(format!(
                "individual_address {individual_address:?}: area and line are 0 to 15, the device 0 to 255"
            ));
        }
        let local_ip = g
            .local_ip
            .map(|ip| {
                ip.parse()
                    .map_err(|_| format!("local_ip {ip:?} is an IP address"))
            })
            .transpose()?;
        Ok(Settings {
            connection,
            gateway,
            interface,
            local_ip,
            individual_address,
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(5000).clamp(500, 60_000)),
            read_on_start: g.read_on_start.unwrap_or(true),
            read_gap: Duration::from_millis(g.read_gap_ms.unwrap_or(50).min(5000)),
        })
    }

    pub fn describe(&self) -> String {
        match (self.connection, self.gateway.as_deref(), self.interface) {
            (Connection::Routing, _, Some(i)) => format!("knx routing on {i}"),
            (Connection::Routing, _, None) => "knx routing".to_string(),
            (Connection::Tcp, Some(g), _) => format!("knx tcp {g}"),
            (_, Some(g), _) => format!("knx {g}"),
            (_, None, _) => "knx".to_string(),
        }
    }
}

/// The IP interface's address, port 3671 unless given.
fn gateway(addr: &str) -> Result<String, String> {
    if addr.is_empty() {
        return Err("give the KNX IP interface's address, such as 10.0.0.40".into());
    }
    let with_port = if addr.parse::<IpAddr>().is_ok() || !addr.contains(':') {
        match addr.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]:3671"),
            _ => format!("{addr}:3671"),
        }
    } else {
        addr.to_string()
    };
    match with_port.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => Ok(with_port),
        _ => Err(format!("{addr} is not a host or host:port")),
    }
}
