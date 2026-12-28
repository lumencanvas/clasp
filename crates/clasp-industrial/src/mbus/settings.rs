//! How an M-Bus gateway reaches the bus: a level converter on a serial
//! port, or an M-Bus gateway that passes the bus through on a TCP port.

use mbus_kit::master::Baud;
use serde::Deserialize;
use serde_json::Value as Json;
use std::time::Duration;

/// The options an M-Bus gateway takes besides the common ones.
pub const OPTIONS: &[&str] = &["baud", "slack_ms", "retries"];

/// How often meters are read when `interval_ms` does not say.
pub const DEFAULT_INTERVAL_MS: u64 = 60_000;

/// Where the bus is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interface {
    /// A level converter on a serial port, opened at 8E1.
    Serial(String),
    /// A gateway or serial server that passes the bus through on TCP.
    Tcp(String),
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub interface: Interface,
    pub baud: Baud,
    /// Time added to every wait for a reply, for converters and TCP
    /// gateways that add delay.
    pub slack: Duration,
    /// How many times a request that got no valid reply is sent again.
    pub retries: u8,
    pub connect_timeout: Duration,
}

#[derive(Deserialize)]
struct Given {
    baud: Option<u32>,
    slack_ms: Option<u64>,
    retries: Option<u8>,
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
        let interface = interface(addr)?;
        let baud = match g.baud {
            None => Baud::B2400,
            Some(b) => Baud::try_from(b).map_err(|_| {
                format!("baud {b}: M-Bus runs at 300, 600, 1200, 2400 (most meters), 4800, 9600, 19200 or 38400")
            })?,
        };
        // A TCP gateway adds its own delay to every reply.
        let slack = g
            .slack_ms
            .unwrap_or(if matches!(interface, Interface::Tcp(_)) {
                300
            } else {
                50
            })
            .min(10_000);
        Ok(Settings {
            interface,
            baud,
            slack: Duration::from_millis(slack),
            retries: g.retries.unwrap_or(2).min(10),
            connect_timeout: Duration::from_secs(5),
        })
    }

    pub fn describe(&self) -> String {
        let at = self.baud.bits_per_second();
        match &self.interface {
            Interface::Serial(path) => format!("mbus {path} at {at} baud"),
            Interface::Tcp(addr) => format!("mbus tcp://{addr} at {at} baud"),
        }
    }
}

/// The interface an address names: `tcp://host:port`, or a serial port
/// (`/dev/ttyUSB0`, `COM3`).
fn interface(addr: &str) -> Result<Interface, String> {
    let addr = addr.trim();
    if addr.is_empty() {
        return Err(
            "give the level converter's serial port, such as /dev/ttyUSB0, or tcp://host:port for an M-Bus gateway"
                .into(),
        );
    }
    if let Some(rest) = addr.strip_prefix("tcp://") {
        return match rest.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => {
                Ok(Interface::Tcp(rest.to_string()))
            }
            _ => Err(format!("{addr}: give the gateway's port, tcp://host:port")),
        };
    }
    if addr.contains("://") {
        return Err(format!(
            "{addr}: an M-Bus bus is a serial port or tcp://host:port"
        ));
    }
    Ok(Interface::Serial(addr.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serial_and_tcp_buses() {
        let s = Settings::from_options("/dev/ttyUSB0", &json!({})).unwrap();
        assert_eq!(s.interface, Interface::Serial("/dev/ttyUSB0".into()));
        assert_eq!(s.baud, Baud::B2400);
        assert_eq!(s.slack, Duration::from_millis(50));
        assert_eq!(s.describe(), "mbus /dev/ttyUSB0 at 2400 baud");
        let s =
            Settings::from_options("tcp://10.0.0.9:10001", &json!({"baud": 9600, "retries": 1}))
                .unwrap();
        assert_eq!(s.interface, Interface::Tcp("10.0.0.9:10001".into()));
        assert_eq!(s.slack, Duration::from_millis(300));
        assert_eq!(s.retries, 1);
        assert_eq!(s.describe(), "mbus tcp://10.0.0.9:10001 at 9600 baud");
        assert!(Settings::from_options("tcp://10.0.0.9", &json!({})).is_err());
        assert!(Settings::from_options("udp://10.0.0.9:1", &json!({})).is_err());
        assert!(Settings::from_options("", &json!({})).is_err());
        let wrong = Settings::from_options("COM3", &json!({"baud": 115200})).unwrap_err();
        assert!(wrong.contains("2400"), "{wrong}");
    }
}
