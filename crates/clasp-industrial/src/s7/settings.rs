//! What an S7 bridge's options say: where the CPU is and how to reach it.

use serde::Deserialize;
use std::time::Duration;

use s7comm::{ConnectionType, Options};

/// The options an S7 bridge reads.
pub const OPTIONS: &[&str] = &[
    "rack",
    "slot",
    "connection",
    "local_tsap",
    "remote_tsap",
    "timeout_ms",
];

/// A CPU, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port`.
    pub addr: String,
    pub options: Options,
}

#[derive(Deserialize)]
struct Given {
    rack: Option<u8>,
    slot: Option<u8>,
    connection: Option<String>,
    local_tsap: Option<serde_json::Value>,
    remote_tsap: Option<serde_json::Value>,
    timeout_ms: Option<u64>,
}

impl Settings {
    /// The settings for the CPU at `addr` (port 102 unless given).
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
            return Err("give the PLC's address".into());
        }
        let has_port = addr
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
            && !addr.ends_with(']');
        let addr = if has_port {
            addr.to_string()
        } else {
            format!("{addr}:{}", s7comm::PORT)
        };
        let kind = match g
            .connection
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("pg") => ConnectionType::Pg,
            Some("op") => ConnectionType::Op,
            Some("basic") | Some("s7") => ConnectionType::Basic,
            Some(other) => return Err(format!("connection {other:?} is pg, op or basic")),
        };
        let rack = g.rack.unwrap_or(0);
        let slot = g.slot.unwrap_or(1);
        if rack > 7 || slot > 31 {
            return Err("a rack is 0 to 7 and a slot 0 to 31".into());
        }
        let mut options = match (&g.local_tsap, &g.remote_tsap) {
            (None, None) => Options::tsaps(0x0100, kind.tsap(rack, slot)),
            (Some(local), Some(remote)) => {
                if g.rack.is_some() || g.slot.is_some() || g.connection.is_some() {
                    return Err("give the rack and slot or the TSAPs, not both".into());
                }
                Options::tsaps(tsap(local)?, tsap(remote)?)
            }
            _ => return Err("give both local_tsap and remote_tsap".into()),
        };
        options.timeout = Duration::from_millis(g.timeout_ms.unwrap_or(3000).max(100));
        Ok(Settings { addr, options })
    }
}

/// A TSAP as tools write it: `"02.00"`, `"0x0200"`, `"0200"`, or 512.
fn tsap(value: &serde_json::Value) -> Result<u16, String> {
    let bad = || format!("TSAP {value} is two bytes, such as \"02.00\" or \"0x0200\"");
    match value {
        serde_json::Value::Number(n) => n
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(bad),
        serde_json::Value::String(text) => {
            let text = text.trim();
            if let Some((hi, lo)) = text.split_once('.') {
                let byte = |b: &str| u8::from_str_radix(b.trim(), 16).map_err(|_| bad());
                return Ok(u16::from_be_bytes([byte(hi)?, byte(lo)?]));
            }
            let hex = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text);
            if hex.len() > 4 {
                return Err(bad());
            }
            u16::from_str_radix(hex, 16).map_err(|_| bad())
        }
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cpu_by_rack_and_slot_on_port_102() {
        let s = Settings::from_options("10.0.0.7", &json!({})).unwrap();
        assert_eq!(s.addr, "10.0.0.7:102");
        assert_eq!(s.options.remote_tsap, 0x0101, "rack 0, slot 1, as a PG");
        assert_eq!(s.options.timeout, Duration::from_secs(3));
        let s = Settings::from_options(
            "plc.local:1102",
            &json!({"slot": 2, "connection": "op", "timeout_ms": 500}),
        )
        .unwrap();
        assert_eq!(s.addr, "plc.local:1102");
        assert_eq!(s.options.remote_tsap, 0x0202);
        assert!(Settings::from_options("x", &json!({"slot": 40})).is_err());
        assert!(Settings::from_options("x", &json!({"connection": "hmi"})).is_err());
        assert!(Settings::from_options(" ", &json!({})).is_err());
    }

    #[test]
    fn a_logo_by_its_tsaps() {
        let s = Settings::from_options(
            "10.0.0.8",
            &json!({"local_tsap": "01.00", "remote_tsap": "0x0200"}),
        )
        .unwrap();
        assert_eq!(
            (s.options.local_tsap, s.options.remote_tsap),
            (0x0100, 0x0200)
        );
        assert_eq!(tsap(&json!("4d.57")), Ok(0x4D57));
        assert_eq!(tsap(&json!(512)), Ok(0x0200));
        assert!(tsap(&json!("1.2.3")).is_err());
        assert!(Settings::from_options("x", &json!({"local_tsap": "01.00"})).is_err());
        assert!(Settings::from_options(
            "x",
            &json!({"local_tsap": "01.00", "remote_tsap": "02.00", "slot": 1})
        )
        .is_err());
    }
}
