//! How an IEC 104 gateway reaches its station.

use serde::Deserialize;
use serde_json::Value as Json;
use std::time::Duration;

/// The options an IEC 104 gateway takes besides the common ones.
pub const OPTIONS: &[&str] = &[
    "common_address",
    "interrogate",
    "interrogation_s",
    "counter_interrogation_s",
    "timeout_ms",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The outstation, `host:port`.
    pub addr: String,
    /// The station address points use when their source names none.
    pub common_address: u16,
    /// Ask each station for all its values once connected.
    pub interrogate: bool,
    /// Ask again this often, besides what the station sends by itself.
    pub interrogation: Option<Duration>,
    /// Ask for counter readings (integrated totals) this often; they are
    /// read once connected when `interrogate` is on, since a station sends
    /// them only when asked.
    pub counter_interrogation: Option<Duration>,
    pub timeout: Duration,
}

#[derive(Deserialize)]
struct Given {
    common_address: Option<u16>,
    interrogate: Option<bool>,
    interrogation_s: Option<u64>,
    counter_interrogation_s: Option<u64>,
    timeout_ms: Option<u64>,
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
        let addr = addr.trim();
        if addr.is_empty() {
            return Err("give the outstation's address, such as 10.0.0.30".into());
        }
        let addr = match addr.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V6(ip)) => format!("[{ip}]:2404"),
            Ok(ip) => format!("{ip}:2404"),
            Err(_) if !addr.contains(':') => format!("{addr}:2404"),
            Err(_) => addr.to_string(),
        };
        let common_address = g.common_address.unwrap_or(1);
        if common_address == 0 || common_address == 0xFFFF {
            return Err("common_address is a station, 1 to 65534".into());
        }
        Ok(Settings {
            addr,
            common_address,
            interrogate: g.interrogate.unwrap_or(true),
            interrogation: g
                .interrogation_s
                .filter(|s| *s > 0)
                .map(|s| Duration::from_secs(s.max(10))),
            counter_interrogation: g
                .counter_interrogation_s
                .filter(|s| *s > 0)
                .map(|s| Duration::from_secs(s.max(10))),
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(10_000).clamp(1000, 120_000)),
        })
    }
}
