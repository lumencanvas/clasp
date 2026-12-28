//! What an ADS bridge's options say: where the PLC is, the AMS addresses
//! on each side, and how long to wait.

use ads::AmsNetId;
use serde::Deserialize;
use std::time::Duration;

/// The options an ADS bridge reads.
pub const OPTIONS: &[&str] = &[
    "ams_net_id",
    "target_net_id",
    "ams_port",
    "notify",
    "timeout_ms",
];

/// The TCP port of a TwinCAT AMS router.
pub const TCP_PORT: u16 = 48898;

/// The AMS port of the first TwinCAT 3 PLC runtime.
pub const PLC_PORT: u16 = 851;

/// A PLC, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port` of its AMS router (port 48898 unless given).
    pub addr: String,
    /// This computer's AMS NetId, as the PLC's route names it. None: its
    /// address toward the PLC with `.1.1`, as TwinCAT names a computer.
    pub source: Option<AmsNetId>,
    /// The PLC's AMS NetId. None: asked of the PLC over UDP, or its
    /// address with `.1.1` if it does not say.
    pub target: Option<AmsNetId>,
    /// The AMS port of the runtime: 851 for the first TwinCAT 3 PLC, 801
    /// for TwinCAT 2.
    pub port: u16,
    /// Points come by device notification, sent when they change.
    pub notify: bool,
    pub timeout: Duration,
}

#[derive(Deserialize)]
struct Given {
    ams_net_id: Option<String>,
    target_net_id: Option<String>,
    ams_port: Option<u16>,
    notify: Option<bool>,
    timeout_ms: Option<u64>,
}

/// An AMS NetId: six numbers, the last ones `1` when left out, so
/// `10.0.0.5` is `10.0.0.5.1.1`.
fn net_id(what: &str, text: Option<String>) -> Result<Option<AmsNetId>, String> {
    match text.as_deref().map(str::trim) {
        None | Some("") | Some("auto") => Ok(None),
        Some(text) => match text.parse::<AmsNetId>() {
            Ok(id) if !id.is_zero() => Ok(Some(id)),
            _ => Err(format!(
                "{what} {text:?} is not an AMS NetId: six numbers from 0 to 255, as 10.0.0.5.1.1"
            )),
        },
    }
}

impl Settings {
    /// The settings for the PLC at `addr`.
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
            format!("{addr}:{TCP_PORT}")
        };
        let port = g.ams_port.unwrap_or(PLC_PORT);
        if port == 0 {
            return Err("ams_port is the runtime's AMS port, such as 851".into());
        }
        Ok(Settings {
            addr,
            source: net_id("ams_net_id", g.ams_net_id)?,
            target: net_id("target_net_id", g.target_net_id)?,
            port,
            notify: g.notify.unwrap_or(false),
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(3000).clamp(100, 60_000)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn port_48898_and_runtime_851_unless_said() {
        let s = Settings::from_options("10.0.0.5", &json!({})).unwrap();
        assert_eq!(s.addr, "10.0.0.5:48898");
        assert_eq!((s.source, s.target, s.port), (None, None, 851));
        assert!(!s.notify);
        assert_eq!(s.timeout, Duration::from_secs(3));
        let s = Settings::from_options(
            "plc.local:48899",
            &json!({
                "ams_net_id": "10.0.0.9.1.1",
                "target_net_id": "5.12.34.56.1.1",
                "ams_port": 801,
                "notify": true,
                "timeout_ms": 50,
            }),
        )
        .unwrap();
        assert_eq!(s.addr, "plc.local:48899");
        assert_eq!(s.source, Some(AmsNetId::new(10, 0, 0, 9, 1, 1)));
        assert_eq!(s.target, Some(AmsNetId::new(5, 12, 34, 56, 1, 1)));
        assert_eq!(s.port, 801);
        assert!(s.notify);
        assert_eq!(s.timeout, Duration::from_millis(100));
        assert_eq!(
            Settings::from_options("x", &json!({"ams_net_id": "auto"}))
                .unwrap()
                .source,
            None
        );
    }

    #[test]
    fn a_net_id_is_six_numbers() {
        // The last numbers 1 when left out, as TwinCAT names a computer.
        assert_eq!(
            Settings::from_options("x", &json!({"target_net_id": "10.0.0.5"}))
                .unwrap()
                .target,
            Some(AmsNetId::new(10, 0, 0, 5, 1, 1))
        );
        for bad in ["10.0.0.5.1.300", "1.2.3.4.5.6.7", "0.0.0.0.0.0", "plc"] {
            let e = Settings::from_options("x", &json!({ "ams_net_id": bad })).unwrap_err();
            assert!(e.contains("not an AMS NetId"), "{bad}: {e}");
        }
        assert!(Settings::from_options("x", &json!({"ams_port": 0})).is_err());
        assert!(Settings::from_options(" ", &json!({})).is_err());
    }
}
