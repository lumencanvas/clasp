//! What a BACnet bridge's options say: which device, how to ask it, and
//! at what priority to write.

use serde::Deserialize;
use std::net::Ipv4Addr;
use std::time::Duration;

/// BACnet/IP's own UDP port.
pub const PORT: u16 = 47808;

/// The options a BACnet bridge reads.
pub const OPTIONS: &[&str] = &[
    "device_id",
    "priority",
    "local_port",
    "interface",
    "timeout_ms",
    "retries",
    "batch",
    "cov",
    "cov_lifetime_s",
    "status_flags",
];

/// A device, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port`, resolved at each connect.
    pub addr: String,
    /// The device's instance, when given: its device object is read at
    /// connect, which a wrong instance fails, and it is needed for nothing
    /// else.
    pub device_id: Option<u32>,
    /// The priority writes go at (1 highest to 16 lowest; 6 is reserved
    /// for minimum on and off times).
    pub priority: u8,
    /// The local UDP port: 0 for any, or 47808 for a device that answers
    /// only to that port.
    pub local_port: u16,
    /// The local address to send from (any unless given).
    pub interface: Ipv4Addr,
    pub timeout: Duration,
    /// Tries after the first, per request.
    pub retries: u8,
    /// The most objects one ReadPropertyMultiple asks for.
    pub batch: usize,
    /// Subscribe to changes of value instead of polling.
    pub cov: bool,
    /// How long a subscription lasts before it is renewed (at half).
    pub cov_lifetime: Duration,
    /// Read Status_Flags beside each present value, so a fault or an
    /// override shows in the point's quality.
    pub status_flags: bool,
}

#[derive(Deserialize)]
struct Given {
    device_id: Option<u32>,
    priority: Option<u8>,
    local_port: Option<u16>,
    interface: Option<String>,
    timeout_ms: Option<u64>,
    retries: Option<u8>,
    batch: Option<usize>,
    cov: Option<bool>,
    cov_lifetime_s: Option<u32>,
    status_flags: Option<bool>,
}

impl Settings {
    /// The settings for the device at `addr` (port 47808 unless given).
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
            return Err("give the device's address".into());
        }
        let has_port = addr
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
        let addr = if has_port {
            addr.to_string()
        } else {
            format!("{addr}:{PORT}")
        };
        if let Some(id) = g.device_id {
            if id > super::source::MAX_INSTANCE {
                return Err(format!(
                    "device_id {id}: an instance is 0 to {}",
                    super::source::MAX_INSTANCE
                ));
            }
        }
        let priority = g.priority.unwrap_or(16);
        if !(1..=16).contains(&priority) || priority == 6 {
            return Err(format!(
                "priority {priority}: 1 to 16, but not 6, which is for minimum on and off times"
            ));
        }
        let interface = match g.interface.as_deref().map(str::trim) {
            None | Some("") => Ipv4Addr::UNSPECIFIED,
            Some(text) => text
                .parse()
                .map_err(|_| format!("interface {text:?} is not an IPv4 address"))?,
        };
        let batch = g.batch.unwrap_or(20);
        if batch == 0 {
            return Err("batch is at least 1".into());
        }
        let lifetime = g.cov_lifetime_s.unwrap_or(300);
        if lifetime < 10 {
            return Err("cov_lifetime_s is at least 10".into());
        }
        Ok(Settings {
            addr,
            device_id: g.device_id,
            priority,
            local_port: g.local_port.unwrap_or(0),
            interface,
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(3000).max(100)),
            retries: g.retries.unwrap_or(1).min(10),
            batch,
            cov: g.cov.unwrap_or(false),
            cov_lifetime: Duration::from_secs(lifetime.into()),
            status_flags: g.status_flags.unwrap_or(true),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults() {
        let s = Settings::from_options("10.0.0.5", &json!({})).unwrap();
        assert_eq!(s.addr, "10.0.0.5:47808");
        assert_eq!(s.priority, 16);
        assert_eq!(s.local_port, 0);
        assert_eq!(s.interface, Ipv4Addr::UNSPECIFIED);
        assert_eq!(s.timeout, Duration::from_secs(3));
        assert_eq!(s.retries, 1);
        assert_eq!(s.batch, 20);
        assert!(!s.cov);
        assert!(s.status_flags);
        let s = Settings::from_options(
            "ahu.local:47809",
            &json!({"device_id": 1001, "priority": 8, "cov": true, "local_port": 47808}),
        )
        .unwrap();
        assert_eq!(s.addr, "ahu.local:47809");
        assert_eq!(s.device_id, Some(1001));
        assert_eq!(s.priority, 8);
        assert!(s.cov);
    }

    #[test]
    fn refusals() {
        for options in [
            json!({"priority": 0}),
            json!({"priority": 6}),
            json!({"priority": 17}),
            json!({"device_id": 4194303}),
            json!({"interface": "eth0"}),
            json!({"batch": 0}),
            json!({"cov_lifetime_s": 5}),
            json!({"cov": "yes"}),
        ] {
            assert!(Settings::from_options("x", &options).is_err(), "{options}");
        }
        assert!(Settings::from_options(" ", &json!({})).is_err());
    }
}
