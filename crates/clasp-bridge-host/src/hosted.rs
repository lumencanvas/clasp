//! A bridge as a host keeps it: which protocol, where, and its options.

use crate::error::HostError;
use clasp_bridge::BridgeSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One bridge a host runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedBridge {
    /// Stable and unique in the host: 1 to 40 of `a-z`, `0-9`, `-`, `_`.
    pub id: String,
    /// What it is for, such as "Lighting desk".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// osc, midi, artnet, sacn, dmx, mqtt, websocket, http, socketio,
    /// modbus, modbus-rtu or opcua.
    pub protocol: String,
    /// The protocol side: a bind address, a broker, a URL, a MIDI port or a
    /// serial port. Left out, the protocol's [`default_addr`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
    /// Where OSC, MIDI and Art-Net send what the router delivers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Protocol options, as `clasp bridge -o` takes them.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map<String, Value>,
    /// Off keeps the bridge without running it.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

fn is_on(enabled: &bool) -> bool {
    *enabled
}

/// The protocol address used when none is given, or `None` when the
/// protocol has no sensible default.
pub fn default_addr(protocol: &str) -> Option<&'static str> {
    Some(match protocol {
        "osc" => "0.0.0.0:9000",
        "midi" => "default",
        "artnet" => "0.0.0.0:6454",
        "sacn" => "",
        "mqtt" | "sparkplug" | "sparkplug-edge" | "zigbee2mqtt" | "zwave-js-ui" | "chirpstack" => {
            "localhost:1883"
        }
        "ttn" => "mqtts://eu1.cloud.thethings.network",
        // Clients of these two can write to the router with the bridge's
        // scopes, so they listen on this machine only unless told otherwise.
        "websocket" => "127.0.0.1:8080",
        "http" => "127.0.0.1:3000",
        // Anyone who reaches it reads the namespace it serves.
        "opcua-server" => "127.0.0.1:4840",
        "opcua-pubsub" => "opc.udp://239.0.0.1:4840",
        // An interface has no name every machine shares; a capture needs
        // none.
        "iec61850-goose" => "",
        _ => return None,
    })
}

/// Protocols that send to an output address of their own.
const WITH_OUTPUT: [&str; 3] = ["osc", "midi", "artnet"];

/// Options that hold a secret: a password, a token, an auth payload.
pub fn is_secret_option(key: &str) -> bool {
    matches!(key, "password" | "token" | "auth")
}

/// What a bridge opens on the host: where it listens, what it connects to,
/// which device it holds. For an operator deciding what to allow.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Reach {
    /// Where it listens, such as `udp 0.0.0.0:9000`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listens: Option<String>,
    /// It listens on every network interface, not this machine only.
    pub every_interface: bool,
    /// What it connects to: a broker, a server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connects: Option<String>,
    /// A MIDI port or a serial port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Where it sends what the router delivers, when that is its own
    /// output address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sends: Option<String>,
    /// Its clients write to the router with the bridge's scopes.
    pub clients_write: bool,
    /// Where it keeps files on the host: an OPC UA bridge's certificates,
    /// when it signs, encrypts or sends a password.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
}

fn every_interface(addr: &str) -> bool {
    addr.is_empty() || addr.starts_with("0.0.0.0") || addr.starts_with("[::]")
}

impl HostedBridge {
    /// The protocol address: as given, or the protocol's default.
    pub fn address(&self) -> Result<String, HostError> {
        match self.addr.as_deref().map(str::trim) {
            Some(addr) if !addr.is_empty() => Ok(addr.to_string()),
            _ => default_addr(&self.protocol)
                .map(str::to_string)
                .ok_or_else(|| {
                    HostError::Config(format!("the {} bridge needs an address", self.protocol))
                }),
        }
    }

    /// The spec [`create_bridge`](crate::create_bridge) builds the bridge from.
    pub fn spec(&self) -> Result<BridgeSpec, HostError> {
        let output = self
            .output
            .as_deref()
            .map(str::trim)
            .filter(|o| !o.is_empty());
        let (target, target_addr) = match output {
            Some(out) => (self.protocol.clone(), out.to_string()),
            None => ("clasp".to_string(), "router".to_string()),
        };
        Ok(BridgeSpec {
            id: self.id.clone(),
            protocol: self.protocol.clone(),
            addr: self.address()?,
            target,
            target_addr,
            options: Some(Value::Object(self.options.clone())),
        })
    }

    /// Whether the host can run it: a good id, a protocol this build has,
    /// and options the protocol takes. Nothing is opened.
    pub fn check(&self) -> Result<(), HostError> {
        let id_ok = (1..=40).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !id_ok {
            return Err(HostError::Config(format!(
                "the id {:?} must be 1 to 40 of a-z, 0-9, - and _",
                self.id
            )));
        }
        if self.label.as_ref().is_some_and(|l| l.chars().count() > 80) {
            return Err(HostError::Config(format!(
                "{}: the label is over 80 characters",
                self.id
            )));
        }
        if !crate::protocol_names().contains(&self.protocol.as_str()) {
            return Err(HostError::Config(format!(
                "{}: this build has no {} bridge (it has {})",
                self.id,
                self.protocol,
                crate::protocol_names().join(", ")
            )));
        }
        if self.output.is_some() && !WITH_OUTPUT.contains(&self.protocol.as_str()) {
            return Err(HostError::Config(format!(
                "{}: only {} bridges take an output",
                self.id,
                WITH_OUTPUT.join(", ")
            )));
        }
        crate::create_bridge(self.spec()?)
            .map(drop)
            .map_err(|e| HostError::Config(format!("{}: {e}", self.id)))
    }

    /// What it opens on the host.
    pub fn reach(&self) -> Reach {
        let addr = self.address().unwrap_or_default();
        let output = self.output.clone().filter(|o| !o.trim().is_empty());
        let option = |key: &str| self.options.get(key).and_then(Value::as_str);
        let listen = |transport: &str| Reach {
            listens: Some(format!("{transport} {addr}")),
            every_interface: every_interface(&addr),
            sends: output.clone(),
            ..Reach::default()
        };
        match self.protocol.as_str() {
            "osc" | "artnet" => listen("udp"),
            "sacn" => Reach {
                listens: Some(match addr.as_str() {
                    "" => "udp 5568".to_string(),
                    at => format!("udp {at}"),
                }),
                every_interface: every_interface(&addr),
                ..Reach::default()
            },
            "midi" => Reach {
                device: Some(if addr == "default" {
                    "the first MIDI port".into()
                } else {
                    addr.clone()
                }),
                sends: output,
                ..Reach::default()
            },
            "dmx" | "modbus-rtu" => Reach {
                device: Some(addr),
                ..Reach::default()
            },
            // An slcan adapter or an M-Bus gateway on TCP is connected to.
            "can" | "j1939" | "canopen" | "mbus"
                if addr.starts_with("tcp://") || addr.starts_with("slcan+tcp://") =>
            {
                Reach {
                    connects: Some(addr),
                    ..Reach::default()
                }
            }
            "can" | "j1939" | "canopen" | "mbus" => Reach {
                device: Some(addr),
                ..Reach::default()
            },
            // PubSub over UDP listens: a group's port it shares with
            // others there, on every interface.
            "opcua-pubsub"
                if !addr.contains("://")
                    || addr.starts_with("opc.udp://")
                    || addr.starts_with("udp://") =>
            {
                let at = addr
                    .trim_start_matches("opc.udp://")
                    .trim_start_matches("udp://")
                    .to_string();
                let host = at.rsplit_once(':').map_or(at.as_str(), |(h, _)| h);
                let group = host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_multicast());
                Reach {
                    listens: Some(if group {
                        format!("multicast {at}")
                    } else {
                        format!("udp {at}")
                    }),
                    every_interface: group || every_interface(&at),
                    ..Reach::default()
                }
            }
            // A capture file is read; an interface is listened to raw.
            "iec61850-goose" => match option("capture").map(str::trim) {
                Some(capture) if !capture.is_empty() => Reach {
                    files: Some(capture.to_string()),
                    ..Reach::default()
                },
                _ => Reach {
                    listens: Some(format!("raw Ethernet on {addr}")),
                    ..Reach::default()
                },
            },
            "websocket" if option("mode") == Some("client") => Reach {
                connects: Some(addr),
                ..Reach::default()
            },
            "websocket" | "http" => Reach {
                clients_write: true,
                ..listen("tcp")
            },
            "opcua-server" => Reach {
                clients_write: self.options.get("writes").and_then(Value::as_bool) == Some(true),
                files: Some(match option("pki_dir").map(str::trim) {
                    Some(dir) if !dir.is_empty() => dir.to_string(),
                    _ => format!("pki/opcua-server/{}", self.id),
                }),
                ..listen("tcp")
            },
            // Files from the IED are saved where files_to says.
            "iec61850" => Reach {
                connects: Some(addr),
                files: option("files_to")
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string),
                ..Reach::default()
            },
            "opcua" => {
                let secured = option("security_policy")
                    .is_some_and(|p| !p.trim().is_empty() && !p.eq_ignore_ascii_case("none"))
                    || option("username").is_some_and(|u| !u.trim().is_empty());
                Reach {
                    connects: Some(addr),
                    files: secured.then(|| option("pki_dir").unwrap_or("pki/opcua").to_string()),
                    ..Reach::default()
                }
            }
            // A fixed local port is a listener another bridge may hold;
            // COV notifications come to it.
            "bacnet" => {
                let port = option("local_port")
                    .and_then(|p| p.trim().parse::<u16>().ok())
                    .or_else(|| {
                        self.options
                            .get("local_port")
                            .and_then(Value::as_u64)
                            .map(|p| p as u16)
                    })
                    .filter(|p| *p != 0);
                let interface = option("interface").map(str::trim).filter(|i| !i.is_empty());
                Reach {
                    connects: Some(addr),
                    listens: port.map(|p| format!("udp {}:{p}", interface.unwrap_or("0.0.0.0"))),
                    every_interface: port.is_some() && interface.is_none(),
                    ..Reach::default()
                }
            }
            // Routing joins the IP routers' group on this interface.
            "knx" if option("connection").map(str::trim) == Some("routing") => Reach {
                listens: Some(format!("multicast 224.0.23.12:3671 on {addr}")),
                every_interface: every_interface(&addr),
                ..Reach::default()
            },
            // Commands from the broker write to the router.
            "sparkplug-edge" => Reach {
                connects: Some(addr),
                clients_write: self.options.get("writes").and_then(Value::as_bool) == Some(true),
                files: option("tls_ca").map(str::to_string),
                ..Reach::default()
            },
            _ => Reach {
                connects: Some(addr),
                files: option("tls_ca")
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                    .map(str::to_string),
                ..Reach::default()
            },
        }
    }
}

/// Check a whole set: each bridge, and that no two share an id.
pub fn check_all(bridges: &[HostedBridge]) -> Result<(), HostError> {
    let mut ids = std::collections::HashSet::new();
    for bridge in bridges {
        bridge.check()?;
        if !ids.insert(bridge.id.as_str()) {
            return Err(HostError::Config(format!(
                "two bridges have the id {}",
                bridge.id
            )));
        }
    }
    Ok(())
}

/// A file of hosted bridges.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgesFile {
    #[serde(default)]
    pub bridges: Vec<HostedBridge>,
}

impl BridgesFile {
    /// Read `path`; a missing file is an empty set.
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} could not be read: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Write to `path` whole or not at all, readable by the owner only, as
    /// options may hold passwords.
    pub fn write(&self, path: &std::path::Path) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let partial = path.with_extension("partial");
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        {
            use std::io::Write;
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            let mut file = open.open(&partial).map_err(fail)?;
            file.write_all(&bytes).map_err(fail)?;
            file.sync_all().map_err(fail)?;
        }
        std::fs::rename(&partial, path).map_err(fail)
    }
}

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod tests;
