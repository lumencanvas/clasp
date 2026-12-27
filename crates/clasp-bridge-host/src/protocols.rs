//! What each protocol takes, for a form that builds a [`HostedBridge`]:
//! what its address is, its default, whether it sends to an output of its
//! own, and its options. The options are those `clasp_bridge` reads.
//!
//! [`HostedBridge`]: crate::HostedBridge

use crate::hosted::default_addr;
use serde::Serialize;

/// One protocol a host can bridge.
#[derive(Clone, Debug, Serialize)]
pub struct ProtocolInfo {
    pub name: &'static str,
    pub title: &'static str,
    /// What `addr` is: `bind` (a local address and port), `broker`, `url`,
    /// `serial` (a serial port) or `midi` (a MIDI port name).
    pub addr_kind: &'static str,
    pub default_addr: Option<&'static str>,
    /// It sends what the router delivers to `output`, a remote address or
    /// a MIDI port.
    pub takes_output: bool,
    /// Its namespace when none is given.
    pub namespace: &'static str,
    pub options: Vec<OptionInfo>,
}

/// One option.
#[derive(Clone, Debug, Serialize)]
pub struct OptionInfo {
    pub key: &'static str,
    /// `text`, `number`, `flag`, `list` (of texts or numbers) or `choice`.
    pub kind: &'static str,
    /// For a choice, the values it takes.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub choices: &'static [&'static str],
    pub help: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

const fn opt(key: &'static str, kind: &'static str, help: &'static str) -> OptionInfo {
    OptionInfo {
        key,
        kind,
        choices: &[],
        help,
        secret: false,
    }
}

const fn choice(
    key: &'static str,
    choices: &'static [&'static str],
    help: &'static str,
) -> OptionInfo {
    OptionInfo {
        key,
        kind: "choice",
        choices,
        help,
        secret: false,
    }
}

const fn secret(key: &'static str, help: &'static str) -> OptionInfo {
    OptionInfo {
        key,
        kind: "text",
        choices: &[],
        help,
        secret: true,
    }
}

fn info(
    name: &'static str,
    title: &'static str,
    addr_kind: &'static str,
    takes_output: bool,
    namespace: &'static str,
    mut options: Vec<OptionInfo>,
) -> ProtocolInfo {
    options.insert(
        0,
        opt(
            "namespace",
            "text",
            "The address space it reads and writes, such as /stage",
        ),
    );
    ProtocolInfo {
        name,
        title,
        addr_kind,
        default_addr: default_addr(name),
        takes_output,
        namespace,
        options,
    }
}

/// Every protocol, built in or not.
fn all() -> Vec<ProtocolInfo> {
    vec![
        info("osc", "OSC", "bind", true, "/osc", vec![]),
        info("midi", "MIDI", "midi", true, "/midi", vec![]),
        info(
            "artnet",
            "Art-Net",
            "bind",
            true,
            "/artnet",
            vec![
                opt(
                    "universe",
                    "number",
                    "The universe, 0 to 15 with net and subnet, else the whole port address",
                ),
                opt("subnet", "number", "The subnet, 0 to 15"),
                opt("net", "number", "The net, 0 to 127"),
            ],
        ),
        info(
            "sacn",
            "sACN (E1.31)",
            "bind",
            false,
            "/sacn",
            vec![
                choice(
                    "mode",
                    &["receiver", "sender", "bidirectional"],
                    "Receive, send, or both",
                ),
                opt("universes", "list", "Universes, such as 1, 2"),
                opt("priority", "number", "Priority it sends at, 0 to 200"),
                opt("source_name", "text", "The name receivers see"),
                opt("multicast", "flag", "Use multicast"),
                opt(
                    "unicast_destinations",
                    "list",
                    "Addresses to send to directly",
                ),
            ],
        ),
        info(
            "dmx",
            "DMX (USB serial)",
            "serial",
            false,
            "/dmx",
            vec![
                choice(
                    "interface",
                    &["enttec-pro", "open-dmx", "ftdi", "virtual"],
                    "The USB interface",
                ),
                opt("universe", "number", "The universe its addresses use"),
                opt("refresh_rate", "number", "Frames a second it sends"),
            ],
        ),
        info(
            "mqtt",
            "MQTT",
            "broker",
            false,
            "/mqtt",
            vec![
                opt(
                    "topics",
                    "list",
                    "Topics it subscribes to, such as sensors/#",
                ),
                opt("username", "text", "The broker user"),
                secret("password", "The broker password"),
                opt("client_id", "text", "Its client id at the broker"),
                opt("qos", "number", "0, 1 or 2"),
                opt("keep_alive", "number", "Seconds between keep-alives"),
                opt(
                    "tls_ca",
                    "text",
                    "A CA file on the host, for a broker with its own CA",
                ),
            ],
        ),
        info(
            "websocket",
            "WebSocket (JSON)",
            "bind",
            false,
            "/ws",
            vec![choice(
                "mode",
                &["server", "client"],
                "Listen for clients, or connect to a server URL",
            )],
        ),
        info(
            "http",
            "HTTP (REST)",
            "bind",
            false,
            "/http",
            vec![
                opt("base_path", "text", "The path its endpoints are under"),
                secret("token", "The bearer token clients must send"),
                opt(
                    "allow_unauthenticated",
                    "flag",
                    "Take requests with no token",
                ),
                opt("cors", "flag", "Answer browsers from other origins"),
                opt("cors_origins", "list", "The origins it answers"),
            ],
        ),
        info(
            "socketio",
            "Socket.IO",
            "url",
            false,
            "/socketio",
            vec![
                opt("sio_namespace", "text", "The Socket.IO namespace"),
                opt("events", "list", "Events it listens for"),
                secret("auth", "The auth payload it connects with, as JSON"),
            ],
        ),
    ]
}

/// The protocols this build can bridge.
pub fn protocols() -> Vec<ProtocolInfo> {
    let built = clasp_bridge::factory::protocols();
    all()
        .into_iter()
        .filter(|p| built.contains(&p.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_protocol_is_described_and_secrets_match() {
        let names: Vec<_> = all().iter().map(|p| p.name).collect();
        for name in [
            "osc",
            "midi",
            "artnet",
            "sacn",
            "dmx",
            "mqtt",
            "websocket",
            "socketio",
            "http",
        ] {
            assert!(names.contains(&name), "{name} is not described");
        }
        for protocol in all() {
            for option in &protocol.options {
                assert_eq!(
                    option.secret,
                    crate::is_secret_option(option.key),
                    "{}.{}",
                    protocol.name,
                    option.key
                );
            }
        }
        let mut built: Vec<_> = protocols().iter().map(|p| p.name).collect();
        let mut factory = clasp_bridge::factory::protocols();
        built.sort_unstable();
        factory.sort_unstable();
        assert_eq!(built, factory);
    }
}
