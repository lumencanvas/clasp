//! What a Logix bridge's options say: where the controller is and how to
//! reach it.

use serde::Deserialize;
use std::time::Duration;

use enip::{Messaging, Options, Route};

/// The options a Logix bridge reads.
pub const OPTIONS: &[&str] = &["slot", "route", "messaging", "timeout_ms"];

/// A controller, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port`.
    pub addr: String,
    pub options: Options,
    /// Where behind the device the controller is, for the status: `slot
    /// 0`, `route 1,2,2,10.0.0.9,1,0`, or `direct`.
    pub place: String,
}

#[derive(Deserialize)]
struct Given {
    slot: Option<u8>,
    route: Option<String>,
    messaging: Option<String>,
    timeout_ms: Option<u64>,
}

impl Settings {
    /// The settings for the device at `addr` (port 44818 unless given).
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
            return Err("give the controller's address".into());
        }
        let has_port = addr
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
            && !addr.ends_with(']');
        let addr = if has_port {
            addr.to_string()
        } else {
            format!("{addr}:{}", enip::PORT)
        };
        let (route, place) = match (g.slot, g.route.as_deref().map(str::trim)) {
            (Some(_), Some(_)) => return Err("give the slot or the route, not both".into()),
            (_, Some("" | "direct" | "none")) => (Route::direct(), "direct".to_string()),
            (_, Some(text)) => {
                let route = Route::parse(text).map_err(|e| e.to_string())?;
                let place = format!("route {route}");
                (route, place)
            }
            (slot, None) => {
                let slot = slot.unwrap_or(0);
                (Route::backplane(slot), format!("slot {slot}"))
            }
        };
        let messaging = match g
            .messaging
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("connected") => Messaging::Connected,
            Some("unconnected") => Messaging::Unconnected,
            Some(other) => return Err(format!("messaging {other:?} is connected or unconnected")),
        };
        let timeout = Duration::from_millis(g.timeout_ms.unwrap_or(3000).max(100));
        Ok(Settings {
            addr,
            options: Options::route(route).messaging(messaging).timeout(timeout),
            place,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn slot_0_on_port_44818_unless_said() {
        let s = Settings::from_options("10.0.0.5", &json!({})).unwrap();
        assert_eq!(s.addr, "10.0.0.5:44818");
        assert_eq!(s.options.route, Route::backplane(0));
        assert_eq!(s.options.messaging, Messaging::Connected);
        assert_eq!(s.options.timeout, Duration::from_secs(3));
        assert_eq!(s.place, "slot 0");
        let s = Settings::from_options(
            "plc.local:44819",
            &json!({"slot": 3, "messaging": "Unconnected", "timeout_ms": 500}),
        )
        .unwrap();
        assert_eq!(s.addr, "plc.local:44819");
        assert_eq!(s.options.route, Route::backplane(3));
        assert_eq!(s.options.messaging, Messaging::Unconnected);
        assert_eq!(s.place, "slot 3");
    }

    #[test]
    fn a_route_or_none() {
        let s = Settings::from_options("x", &json!({"route": "1,2,2,10.0.0.9,1,0"})).unwrap();
        assert_eq!(s.place, "route 1,2,2,10.0.0.9,1,0");
        let micro = Settings::from_options("x", &json!({"route": "direct"})).unwrap();
        assert!(micro.options.route.is_direct());
        assert_eq!(micro.place, "direct");
        assert!(Settings::from_options("x", &json!({"route": ""}))
            .unwrap()
            .options
            .route
            .is_direct());
        assert!(Settings::from_options("x", &json!({"route": "1"})).is_err());
        assert!(Settings::from_options("x", &json!({"slot": 1, "route": "1,0"})).is_err());
        assert!(Settings::from_options("x", &json!({"messaging": "fast"})).is_err());
        assert!(Settings::from_options("x", &json!({"slot": 300})).is_err());
        assert!(Settings::from_options(" ", &json!({})).is_err());
    }
}
