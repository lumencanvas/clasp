//! How a CAN gateway reaches the bus, and what is on it.

use serde::Deserialize;
use serde_json::Value as Json;
use std::sync::Arc;
use std::time::Duration;

use super::dbc::Database;

/// The options a CAN gateway takes besides the common ones.
pub const OPTIONS: &[&str] = &[
    "dbc",
    "bitrate",
    "serial_baud",
    "listen_only",
    "stale_ms",
    "timeout_ms",
];

/// The options a J1939 gateway takes besides the common ones: the CAN
/// ones, the address it sends from and how often it asks again.
pub const J1939_OPTIONS: &[&str] = &[
    "dbc",
    "bitrate",
    "serial_baud",
    "listen_only",
    "stale_ms",
    "timeout_ms",
    "address",
    "request_s",
];

/// Where the bus is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interface {
    /// A SocketCAN interface (Linux): `can0`, `vcan0`.
    Socket(String),
    /// An slcan adapter on a serial port.
    Serial(String),
    /// An slcan adapter behind a TCP serial server (ser2net and the like).
    Tcp(String),
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub interface: Interface,
    pub dbc: Option<Arc<Database>>,
    /// The bus's bit rate, which an slcan adapter is set to (SocketCAN's
    /// is set with `ip link`).
    pub bitrate: u32,
    pub serial_baud: u32,
    /// Open an slcan adapter listening only: it sends nothing, not even
    /// acknowledgements.
    pub listen_only: bool,
    /// A message not heard for this long makes its points uncertain; by
    /// default three times its DBC cycle time, and never for a message
    /// with none.
    pub stale: Option<Duration>,
    pub stale_off: bool,
    pub timeout: Duration,
    /// Set for a J1939 bus.
    pub j1939: Option<J1939>,
}

/// How a J1939 gateway takes part in the bus.
#[derive(Clone, Debug)]
pub struct J1939 {
    /// The source address its requests and writes are sent from. It does
    /// not claim it, so no node on the bus may use it.
    pub address: u8,
    /// How often a point's `request` and DM2 are asked for again.
    pub request_every: Duration,
}

#[derive(Deserialize)]
struct Given {
    dbc: Option<String>,
    bitrate: Option<u32>,
    serial_baud: Option<u32>,
    listen_only: Option<bool>,
    stale_ms: Option<u64>,
    timeout_ms: Option<u64>,
    address: Option<Json>,
    request_s: Option<u64>,
}

impl Settings {
    pub fn from_options(addr: &str, options: &Json) -> Result<Settings, String> {
        Settings::read(addr, options, false)
    }

    /// The settings of a J1939 gateway.
    pub fn j1939_from_options(addr: &str, options: &Json) -> Result<Settings, String> {
        Settings::read(addr, options, true)
    }

    fn read(addr: &str, options: &Json, j1939: bool) -> Result<Settings, String> {
        let names = if j1939 { J1939_OPTIONS } else { OPTIONS };
        let mut own = serde_json::Map::new();
        if let Json::Object(map) = options {
            for key in names {
                if let Some(v) = map.get(*key) {
                    own.insert(key.to_string(), v.clone());
                }
            }
        }
        let g: Given =
            serde_json::from_value(Json::Object(own)).map_err(|e| format!("options: {e}"))?;
        let dbc = match g.dbc.as_deref().map(str::trim) {
            Some(text) if !text.is_empty() => Some(Arc::new(Database::parse(text)?)),
            _ => None,
        };
        // J1939 buses run at 250 kbit/s, or 500 (J1939-14).
        let bitrate = g.bitrate.unwrap_or(if j1939 { 250_000 } else { 500_000 });
        let interface = interface(addr)?;
        if !matches!(interface, Interface::Socket(_)) {
            super::slcan::bitrate_code(bitrate)?;
        }
        let j1939 = if j1939 {
            let address = match &g.address {
                None => super::j1939::SERVICE_TOOL,
                Some(Json::Number(n)) => super::j1939::address(&n.to_string())?,
                Some(Json::String(s)) => super::j1939::address(s)?,
                Some(other) => return Err(format!("address: {other} is not a source address")),
            };
            Some(J1939 {
                address,
                request_every: Duration::from_secs(g.request_s.unwrap_or(10).clamp(1, 3600)),
            })
        } else {
            None
        };
        Ok(Settings {
            j1939,
            interface,
            dbc,
            bitrate,
            serial_baud: g.serial_baud.unwrap_or(115_200),
            listen_only: g.listen_only.unwrap_or(false),
            stale: g
                .stale_ms
                .filter(|ms| *ms > 0)
                .map(|ms| Duration::from_millis(ms.max(10))),
            stale_off: g.stale_ms == Some(0),
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(2000).clamp(200, 60_000)),
        })
    }

    pub fn describe(&self) -> String {
        let bus = if self.j1939.is_some() { "j1939" } else { "can" };
        match &self.interface {
            Interface::Socket(name) => format!("{bus} {name}"),
            Interface::Serial(path) => {
                format!("{bus} slcan {path} at {} kbit/s", self.bitrate / 1000)
            }
            Interface::Tcp(addr) => {
                format!("{bus} slcan tcp://{addr} at {} kbit/s", self.bitrate / 1000)
            }
        }
    }

    /// How long a message may go unheard before its points are uncertain.
    pub fn stale_after(&self, cycle_ms: Option<u64>) -> Option<Duration> {
        if self.stale_off {
            return None;
        }
        self.stale
            .or_else(|| cycle_ms.map(|ms| Duration::from_millis((ms * 3).max(50))))
    }
}

/// The interface an address names: `can0` or `socketcan:can0`,
/// `tcp://host:port`, or a serial port (`/dev/ttyACM0`, `COM3`,
/// `slcan:/dev/ttyACM0`).
fn interface(addr: &str) -> Result<Interface, String> {
    let addr = addr.trim();
    if addr.is_empty() {
        return Err(
            "give the CAN interface: can0 (SocketCAN), a serial adapter's port, or tcp://host:port"
                .into(),
        );
    }
    if let Some(name) = addr.strip_prefix("socketcan:") {
        return Ok(Interface::Socket(name.trim().to_string()));
    }
    if let Some(rest) = addr
        .strip_prefix("tcp://")
        .or_else(|| addr.strip_prefix("slcan+tcp://"))
    {
        if !rest.contains(':') {
            return Err(format!(
                "{addr}: give the serial server's port, tcp://host:port"
            ));
        }
        return Ok(Interface::Tcp(rest.to_string()));
    }
    if let Some(path) = addr.strip_prefix("slcan:") {
        return Ok(Interface::Serial(path.trim().to_string()));
    }
    let socket_like = addr.len() <= 15
        && addr
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && addr.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && addr.chars().last().is_some_and(|c| c.is_ascii_digit())
        && !addr.to_ascii_uppercase().starts_with("COM");
    Ok(if socket_like {
        Interface::Socket(addr.to_string())
    } else {
        Interface::Serial(addr.to_string())
    })
}
