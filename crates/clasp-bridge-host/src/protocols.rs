//! What each protocol takes, for a form that builds a [`HostedBridge`]:
//! what its address is, its default, whether it sends to an output of its
//! own, and its options. The options are those `clasp_bridge` reads.
//!
//! [`HostedBridge`]: crate::HostedBridge

use crate::hosted::default_addr;
use serde::Serialize;

mod can;
mod canopen;
mod fins;
mod iec104;
mod iec61850;
mod knx;
mod mbus;
mod melsec;
mod mtconnect;
mod profiles;
mod pubsub;

/// One protocol a host can bridge.
#[derive(Clone, Debug, Serialize)]
pub struct ProtocolInfo {
    pub name: &'static str,
    pub title: &'static str,
    /// What `addr` is: `bind` (a local address and port), `broker`, `url`,
    /// `device` (a device's host, with its port if not the protocol's),
    /// `serial` (a serial port) or `midi` (a MIDI port name).
    pub addr_kind: &'static str,
    pub default_addr: Option<&'static str>,
    /// It sends what the router delivers to `output`, a remote address or
    /// a MIDI port.
    pub takes_output: bool,
    /// Its namespace when none is given.
    pub namespace: &'static str,
    pub options: Vec<OptionInfo>,
    /// Its device can be looked through for points ([`crate::browse`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub browses: bool,
}

/// One option.
#[derive(Clone, Debug, Serialize)]
pub struct OptionInfo {
    pub key: &'static str,
    /// `text`, `number`, `flag`, `list` (of texts or numbers), `choice`,
    /// `json` (an object, such as named poll intervals), `file` (long
    /// text, such as a DBC file, pasted or loaded from a file) or `points`
    /// (a table of device points, see `clasp_industrial::PointConfig`).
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
        browses: crate::browses(name),
    }
}

/// Every protocol, built in or not.
fn all() -> Vec<ProtocolInfo> {
    let mut all = vec![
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
            "modbus",
            "Modbus TCP",
            "device",
            false,
            "/modbus",
            modbus_options(vec![choice(
                "framing",
                &["tcp", "rtu"],
                "Modbus TCP frames, or RTU frames for a serial gateway",
            )]),
        ),
        info(
            "modbus-rtu",
            "Modbus RTU (serial)",
            "serial",
            false,
            "/modbus",
            modbus_options(vec![
                opt("baud", "number", "Bits a second (19200)"),
                choice("parity", &["even", "odd", "none"], "Parity (even)"),
                opt("data_bits", "number", "7 or 8 (8)"),
                opt("stop_bits", "number", "1 or 2 (1)"),
            ]),
        ),
        info("opcua", "OPC UA", "url", false, "/opcua", opcua_options()),
        info("s7", "Siemens S7", "device", false, "/s7", s7_options()),
        melsec::info_melsec(),
        fins::info_fins(),
        mtconnect::info_mtconnect(),
        pubsub::info_pubsub(),
        knx::info_knx(),
        iec104::info_iec104(),
        iec61850::info_iec61850(),
        iec61850::info_goose(),
        can::info_can(),
        can::info_j1939(),
        canopen::info_canopen(),
        mbus::info_mbus(),
        info(
            "logix",
            "Allen-Bradley Logix",
            "device",
            false,
            "/logix",
            logix_options(),
        ),
        info(
            "ads",
            "Beckhoff TwinCAT (ADS)",
            "device",
            false,
            "/ads",
            ads_options(),
        ),
        info(
            "bacnet",
            "BACnet/IP",
            "device",
            false,
            "/bacnet",
            bacnet_options(),
        ),
        info(
            "sparkplug",
            "Sparkplug B",
            "broker",
            false,
            "/sparkplug",
            broker_options(vec![
                opt(
                    "group",
                    "list",
                    "The Sparkplug groups it listens to (all when empty)",
                ),
                opt(
                    "host_id",
                    "text",
                    "The host id its STATE goes out as (clasp-<id>)",
                ),
                opt(
                    "writes",
                    "flag",
                    "Send writes to the nodes as commands (off until turned on)",
                ),
                opt(
                    "rebirth",
                    "flag",
                    "Ask a node to rebirth when the gateway has missed something (on)",
                ),
            ]),
        ),
        info(
            "opcua-server",
            "OPC UA server",
            "bind",
            false,
            "/plant",
            opcua_server_options(),
        ),
        info(
            "sparkplug-edge",
            "Sparkplug B edge node",
            "broker",
            false,
            "/edge",
            broker_options(vec![
                opt("group", "text", "The Sparkplug group id (CLASP)"),
                opt("node", "text", "The edge node id (the bridge's id)"),
                opt(
                    "primary_host",
                    "text",
                    "A host to wait for before the node is born",
                ),
                opt(
                    "writes",
                    "flag",
                    "Let a host's commands write the params (off until turned on)",
                ),
            ]),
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
    ];
    all.extend(profiles::infos());
    all
}

/// `options`, then what a bridge on an MQTT broker takes.
fn broker_options(mut options: Vec<OptionInfo>) -> Vec<OptionInfo> {
    options.extend([
        opt("username", "text", "The broker user"),
        secret("password", "The broker password"),
        opt("client_id", "text", "Its client id at the broker"),
        opt("keep_alive", "number", "Seconds between keep-alives (30)"),
        opt(
            "tls_ca",
            "text",
            "A PEM file of the CAs to trust for an mqtts:// broker",
        ),
    ]);
    options
}

/// What every Modbus bridge takes, then `more`.
fn modbus_options(more: Vec<OptionInfo>) -> Vec<OptionInfo> {
    let mut options = vec![
        opt(
            "points",
            "points",
            "The device's points: name, source, type and more",
        ),
        opt("unit", "number", "The device's unit id (1)"),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the device (off until turned on)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (1000)",
        ),
        opt(
            "write_multiple",
            "flag",
            "Write one register with function 16 instead of 6",
        ),
        opt(
            "max_gap",
            "number",
            "Unread registers allowed inside one read (0)",
        ),
        opt("max_block", "number", "The most registers one read takes"),
    ];
    options.extend(more);
    options
}

/// What an S7 bridge takes.
fn s7_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The PLC's points: name, S7 address (DB1.DBD4, M0.1), type and more",
        ),
        opt("rack", "number", "The CPU's rack (0)"),
        opt(
            "slot",
            "number",
            "The CPU's slot (1 for an S7-1200 or S7-1500, 2 for an S7-300)",
        ),
        choice(
            "connection",
            &["pg", "op", "basic"],
            "What the PLC takes the connection for (pg)",
        ),
        opt(
            "local_tsap",
            "text",
            "In place of rack and slot, for a LOGO! or S7-200: this end's TSAP (01.00)",
        ),
        opt("remote_tsap", "text", "The PLC's TSAP (02.00)"),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the PLC (off until turned on)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (3000)",
        ),
        opt(
            "max_gap",
            "number",
            "Unread bytes allowed inside one read (0)",
        ),
        opt("max_block", "number", "The most bytes one read takes (222)"),
    ]
}

/// What an OPC UA server bridge takes.
fn opcua_server_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "endpoint_host",
            "text",
            "The name clients reach this computer by, for its endpoints (this computer's name on 0.0.0.0)",
        ),
        choice(
            "security",
            &["none", "encrypt"],
            "none: one open endpoint for anyone; encrypt: signed and encrypted, Basic256Sha256 and Aes256Sha256RsaPss",
        ),
        opt(
            "username",
            "text",
            "The one user clients sign in as (needs security encrypt); anonymous without it",
        ),
        secret("password", "That user's password"),
        opt(
            "trust_clients",
            "flag",
            "Trust every client's certificate, not only those moved to the trusted folder",
        ),
        opt(
            "pki_dir",
            "text",
            "Where its certificate and the clients' are kept (pki/opcua-server/<id>)",
        ),
        opt(
            "namespace_uri",
            "text",
            "The OPC UA namespace its nodes are in (urn:clasp)",
        ),
        opt(
            "writes",
            "flag",
            "Let clients write the params (off until turned on)",
        ),
    ]
}

fn bacnet_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The device's points: name and object (AV3, analog-value:3, AI1.units)",
        ),
        opt(
            "device_id",
            "number",
            "The device's instance, checked when it connects (optional)",
        ),
        opt(
            "priority",
            "number",
            "The priority writes go at, 1 to 16 but not 6 (16)",
        ),
        opt(
            "interface",
            "text",
            "The local IPv4 address to send from (any unless given)",
        ),
        opt(
            "retries",
            "number",
            "How many times a request is sent again before the device is taken as gone (1)",
        ),
        opt(
            "batch",
            "number",
            "The most properties read in one request (20)",
        ),
        opt(
            "cov_lifetime_s",
            "number",
            "How long a change of value subscription lasts before it is renewed, in seconds (300)",
        ),
        opt(
            "status_flags",
            "flag",
            "Read each point's status flags too, for its quality",
        ),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "cov",
            "flag",
            "Have the device send changes of value instead of polling it",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the device (off until turned on)",
        ),
        opt(
            "local_port",
            "number",
            "The UDP port to send from: 0 for any, 47808 for a device that answers only there",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (3000)",
        ),
    ]
}

/// What a Logix bridge takes.
fn logix_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The controller's points: name and tag (Speed, Pump.Amps, Program:Main.Step, Flags.3)",
        ),
        opt(
            "slot",
            "number",
            "The controller's slot in the chassis (0, as a CompactLogix is)",
        ),
        opt(
            "route",
            "text",
            "In place of the slot: the path through modules (1,2,2,10.0.0.9,1,0), or direct for a Micro800",
        ),
        choice(
            "messaging",
            &["connected", "unconnected"],
            "How requests go (connected, which falls back by itself)",
        ),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the controller (off until turned on)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (3000)",
        ),
    ]
}

/// What an ADS bridge takes.
fn ads_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The PLC's points: name and symbol (MAIN.fTemp, GVL.aSpeeds[2], MAIN.stMotor.fAmps), or 0x4020:10 with a type",
        ),
        opt(
            "ams_net_id",
            "text",
            "This computer's AMS NetId, as the PLC's route for it says (its address and .1.1)",
        ),
        opt(
            "target_net_id",
            "text",
            "The PLC's AMS NetId (asked of the PLC, else its address and .1.1)",
        ),
        opt(
            "ams_port",
            "number",
            "The runtime's AMS port (851, the first TwinCAT 3 PLC; 801 for TwinCAT 2)",
        ),
        opt(
            "notify",
            "flag",
            "Have the PLC send each change, looking every poll interval, instead of reading the points",
        ),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the PLC (off until turned on)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (3000)",
        ),
    ]
}

/// What an OPC UA bridge takes.
fn opcua_options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The nodes to read: name, source (a node id such as ns=2;s=Temp) and more",
        ),
        opt(
            "interval_ms",
            "number",
            "How often the server sends changes, in ms (1000)",
        ),
        opt("groups", "json", "More intervals, such as {\"fast\": 100}"),
        opt(
            "writes",
            "flag",
            "Let writes reach the server (off until turned on)",
        ),
        choice(
            "security_policy",
            &[
                "None",
                "Basic256Sha256",
                "Aes128Sha256RsaOaep",
                "Aes256Sha256RsaPss",
            ],
            "How messages are secured (None)",
        ),
        choice(
            "security_mode",
            &["SignAndEncrypt", "Sign", "None"],
            "Sign, or sign and encrypt (the default with a policy)",
        ),
        opt("username", "text", "Sign in as this user, not anonymously"),
        secret("password", "The user's password"),
        choice(
            "trust",
            &["first", "listed", "any"],
            "Server certificates: the first seen, those in trusted/, or any",
        ),
        opt(
            "pki_dir",
            "text",
            "Where its certificates are kept on the host (pki/opcua)",
        ),
        opt("timeout_ms", "number", "How long a request may take (5000)"),
    ]
}

/// The protocols this build can bridge.
pub fn protocols() -> Vec<ProtocolInfo> {
    let built = crate::protocol_names();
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
            "modbus",
            "modbus-rtu",
            "opcua",
            "s7",
            "melsec",
            "fins",
            "logix",
            "ads",
            "bacnet",
            "sparkplug",
            "sparkplug-edge",
            "opcua-server",
            "zigbee2mqtt",
            "zwave-js-ui",
            "chirpstack",
            "ttn",
            "mtconnect",
            "knx",
            "iec104",
            "iec61850",
            "iec61850-goose",
            "can",
            "j1939",
            "canopen",
            "mbus",
            "opcua-pubsub",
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
        let mut factory = crate::protocol_names();
        built.sort_unstable();
        factory.sort_unstable();
        assert_eq!(built, factory);
    }
}
