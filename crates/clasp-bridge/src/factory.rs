//! Build any bridge from a protocol name, an address and JSON options.
//!
//! The bridge service (the Bridge app's backend) and `clasp bridge` both
//! create bridges here, so a protocol takes the same options everywhere.

#[allow(unused_imports)]
use crate::{Bridge, BridgeError, Result};

#[cfg(feature = "artnet")]
use crate::{ArtNetBridge, ArtNetBridgeConfig};
#[cfg(feature = "dmx")]
use crate::{DmxBridge, DmxBridgeConfig, DmxInterfaceType};
#[cfg(feature = "http")]
use crate::{HttpBridge, HttpBridgeConfig, HttpMode};
#[cfg(feature = "midi")]
use crate::{MidiBridge, MidiBridgeConfig};
#[cfg(feature = "mqtt")]
use crate::{MqttBridge, MqttBridgeConfig};
#[cfg(feature = "osc")]
use crate::{OscBridge, OscBridgeConfig};
#[cfg(feature = "sacn")]
use crate::{SacnBridge, SacnBridgeConfig, SacnMode};
#[cfg(feature = "socketio")]
use crate::{SocketIOBridge, SocketIOBridgeConfig};
#[cfg(feature = "websocket")]
use crate::{WebSocketBridge, WebSocketBridgeConfig, WsMode};

/// What to build.
#[derive(Debug, Clone, Default)]
pub struct BridgeSpec {
    /// Bridge id, used where the protocol needs a unique name (MQTT client id).
    pub id: String,
    /// Protocol: osc, midi, artnet, sacn, dmx, mqtt, websocket, http, socketio.
    pub protocol: String,
    /// The protocol side's address: a bind address, a URL, a broker, a MIDI
    /// port or a serial port, depending on the protocol.
    pub addr: String,
    /// Where signals go. `clasp` for a CLASP router; for OSC, MIDI and
    /// Art-Net, naming the same protocol makes `target_addr` the output.
    pub target: String,
    /// The output address when `target` names the bridge's own protocol.
    pub target_addr: String,
    /// Protocol options (see the protocol docs).
    pub options: Option<serde_json::Value>,
}

/// The protocols this build can create.
pub fn protocols() -> Vec<&'static str> {
    [
        ("osc", cfg!(feature = "osc")),
        ("midi", cfg!(feature = "midi")),
        ("artnet", cfg!(feature = "artnet")),
        ("sacn", cfg!(feature = "sacn")),
        ("dmx", cfg!(feature = "dmx")),
        ("mqtt", cfg!(feature = "mqtt")),
        ("websocket", cfg!(feature = "websocket")),
        ("socketio", cfg!(feature = "socketio")),
        ("http", cfg!(feature = "http")),
    ]
    .into_iter()
    .filter(|(_, on)| *on)
    .map(|(name, _)| name)
    .collect()
}

/// Build (but do not start) the bridge `spec` describes.
// With no protocol features the match has only its error arm.
#[allow(unused_variables, unreachable_code)]
pub fn create_bridge(spec: BridgeSpec) -> Result<Box<dyn Bridge>> {
    let BridgeSpec {
        id,
        protocol: source,
        addr: source_addr,
        target,
        target_addr,
        options: extra_config,
    } = spec;
    let extra_config = &extra_config;

    let bridge: Box<dyn Bridge> = match source.as_str() {
        #[cfg(feature = "osc")]
        "osc" => {
            let config = OscBridgeConfig {
                bind_addr: source_addr.clone(),
                remote_addr: if target == "osc" {
                    Some(target_addr.clone())
                } else {
                    None
                },
                namespace: "/osc".to_string(),
            };
            Box::new(OscBridge::new(config))
        }

        #[cfg(feature = "midi")]
        "midi" => {
            let config = MidiBridgeConfig {
                input_port: if source_addr == "default" {
                    None
                } else {
                    Some(source_addr.clone())
                },
                output_port: if target == "midi" && target_addr != "default" {
                    Some(target_addr.clone())
                } else {
                    None
                },
                namespace: "/midi".to_string(),
                device_name: "default".to_string(),
            };
            Box::new(MidiBridge::new(config))
        }

        #[cfg(feature = "artnet")]
        "artnet" => {
            let universes = extra_config
                .as_ref()
                .and_then(|c| c.get("universe"))
                .and_then(|v| v.as_u64())
                .map(|u| vec![u as u16])
                .unwrap_or_default();

            let config = ArtNetBridgeConfig {
                bind_addr: source_addr.clone(),
                remote_addr: if target == "artnet" {
                    Some(target_addr.clone())
                } else {
                    None
                },
                universes,
                namespace: "/artnet".to_string(),
            };
            Box::new(ArtNetBridge::new(config))
        }

        #[cfg(feature = "dmx")]
        "dmx" => {
            let universe = extra_config
                .as_ref()
                .and_then(|c| c.get("universe"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u16;

            // "enttec-pro", "open-dmx", "ftdi" or "virtual". Configs from
            // before the interface was chosen get virtual output, as before.
            let interface_name = extra_config
                .as_ref()
                .and_then(|c| c.get("interface"))
                .and_then(|v| v.as_str())
                .unwrap_or("virtual");
            let interface_type = DmxInterfaceType::from_name(interface_name).ok_or_else(|| {
                BridgeError::Other(format!("Unknown DMX interface: {}", interface_name))
            })?;
            let refresh_rate = extra_config
                .as_ref()
                .and_then(|c| c.get("refresh_rate"))
                .and_then(|v| v.as_f64())
                .unwrap_or(40.0);

            let config = DmxBridgeConfig {
                port: Some(source_addr.clone()),
                interface_type,
                universe,
                namespace: "/dmx".to_string(),
                refresh_rate,
            };
            Box::new(DmxBridge::new(config))
        }

        #[cfg(feature = "mqtt")]
        "mqtt" => Box::new(MqttBridge::new(mqtt_config(
            &id,
            &source_addr,
            extra_config,
        ))),

        #[cfg(feature = "websocket")]
        "websocket" => {
            let mode_str = extra_config
                .as_ref()
                .and_then(|c| c.get("mode"))
                .and_then(|v| v.as_str())
                .unwrap_or("server");

            let (mode, url) = if mode_str == "client" {
                // Client mode: source_addr is the WebSocket URL
                let url = if source_addr.starts_with("ws://") || source_addr.starts_with("wss://") {
                    source_addr.clone()
                } else {
                    format!("ws://{}", source_addr)
                };
                (WsMode::Client, url)
            } else {
                // Server mode: source_addr is bind address
                (WsMode::Server, source_addr.clone())
            };

            let config = WebSocketBridgeConfig {
                mode,
                url,
                path: None,
                format: crate::WsMessageFormat::Json,
                ping_interval_secs: 30,
                auto_reconnect: true,
                reconnect_delay_secs: 5,
                headers: std::collections::HashMap::new(),
                namespace: "/ws".to_string(),
            };
            Box::new(WebSocketBridge::new(config))
        }

        #[cfg(feature = "http")]
        "http" => {
            let base_path = extra_config
                .as_ref()
                .and_then(|c| c.get("base_path"))
                .and_then(|v| v.as_str())
                .unwrap_or("/api")
                .to_string();

            let cors = extra_config
                .as_ref()
                .and_then(|c| c.get("cors"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let config = HttpBridgeConfig {
                mode: HttpMode::Server,
                url: source_addr.clone(),
                endpoints: vec![],
                cors_enabled: cors,
                cors_origins: vec![],
                base_path,
                timeout_secs: 30,
                namespace: "/http".to_string(),
                poll_interval_ms: 0,
                poll_endpoints: vec![],
            };
            Box::new(HttpBridge::new(config))
        }

        #[cfg(feature = "socketio")]
        "socketio" => {
            let sio_namespace = extra_config
                .as_ref()
                .and_then(|c| c.get("sio_namespace"))
                .and_then(|v| v.as_str())
                .unwrap_or("/")
                .to_string();

            let events = extra_config
                .as_ref()
                .and_then(|c| c.get("events"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| e.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec!["message".to_string()]);

            let auth = extra_config.as_ref().and_then(|c| c.get("auth")).cloned();

            let config = SocketIOBridgeConfig {
                url: source_addr.clone(),
                sio_namespace,
                events,
                auth,
                reconnect: true,
                namespace: "/socketio".to_string(),
            };
            Box::new(SocketIOBridge::new(config))
        }

        #[cfg(feature = "sacn")]
        "sacn" => {
            // Parse mode from config
            let mode = extra_config
                .as_ref()
                .and_then(|c| c.get("mode"))
                .and_then(|v| v.as_str())
                .map(|s| match s {
                    "sender" => SacnMode::Sender,
                    "bidirectional" => SacnMode::Bidirectional,
                    _ => SacnMode::Receiver,
                })
                .unwrap_or(SacnMode::Receiver);

            // Parse universes from config or default to [1]
            let universes: Vec<u16> = extra_config
                .as_ref()
                .and_then(|c| c.get("universes"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64().map(|n| n as u16))
                        .collect()
                })
                .unwrap_or_else(|| vec![1]);

            let priority = extra_config
                .as_ref()
                .and_then(|c| c.get("priority"))
                .and_then(|v| v.as_u64())
                .map(|n| n as u8)
                .unwrap_or(100);

            let source_name = extra_config
                .as_ref()
                .and_then(|c| c.get("source_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("CLASP sACN Bridge")
                .to_string();

            let multicast = extra_config
                .as_ref()
                .and_then(|c| c.get("multicast"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let unicast_destinations: Vec<String> = extra_config
                .as_ref()
                .and_then(|c| c.get("unicast_destinations"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();

            let config = SacnBridgeConfig {
                mode,
                universes,
                source_name,
                priority,
                bind_address: if source_addr.is_empty() {
                    None
                } else {
                    Some(source_addr.clone())
                },
                multicast,
                unicast_destinations,
                namespace: "/sacn".to_string(),
                preview: false,
                sync_address: 0,
            };
            Box::new(SacnBridge::new(config))
        }

        _ => {
            return Err(BridgeError::Other(format!(
                "Unsupported source protocol: {}",
                source
            )));
        }
    };

    Ok(bridge)
}

/// The MQTT bridge's config: `addr` is the broker as `host:port`; options
/// are `topics`, `username`, `password`, `client_id`, `qos` and `keep_alive`.
#[cfg(feature = "mqtt")]
fn mqtt_config(
    id: &str,
    source_addr: &str,
    extra_config: &Option<serde_json::Value>,
) -> MqttBridgeConfig {
    let subscribe_topics = extra_config
        .as_ref()
        .and_then(|c| c.get("topics"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str().map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| vec!["#".to_string()]);

    // Parse host:port from source_addr
    let (broker_host, broker_port) = if let Some(idx) = source_addr.rfind(':') {
        let host = source_addr[..idx].to_string();
        let port = source_addr[idx + 1..].parse().unwrap_or(1883);
        (host, port)
    } else {
        (source_addr.to_string(), 1883)
    };

    let option = |key: &str| extra_config.as_ref().and_then(|c| c.get(key));
    let text = |key: &str| {
        option(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    MqttBridgeConfig {
        broker_host,
        broker_port,
        client_id: text("client_id").unwrap_or_else(|| format!("clasp-bridge-{}", id)),
        username: text("username"),
        password: text("password"),
        subscribe_topics,
        qos: option("qos")
            .and_then(|v| v.as_u64())
            .map(|q| q.min(2) as u8)
            .unwrap_or(0),
        keep_alive_secs: option("keep_alive")
            .and_then(|v| v.as_u64())
            .filter(|k| *k > 0)
            .map(|k| k.min(u16::MAX as u64) as u16)
            .unwrap_or(60),
        namespace: "/mqtt".to_string(),
    }
}

#[cfg(all(test, feature = "mqtt"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mqtt_takes_credentials_and_session_options() {
        let c = mqtt_config(
            "b1",
            "broker.local:8883",
            &Some(json!({
                "topics": ["a/#"], "username": "u", "password": "p",
                "client_id": "mine", "qos": 7, "keep_alive": 30
            })),
        );
        assert_eq!(
            (c.broker_host.as_str(), c.broker_port),
            ("broker.local", 8883)
        );
        assert_eq!(c.subscribe_topics, vec!["a/#"]);
        assert_eq!(c.username.as_deref(), Some("u"));
        assert_eq!(c.password.as_deref(), Some("p"));
        assert_eq!(c.client_id, "mine");
        assert_eq!((c.qos, c.keep_alive_secs), (2, 30));

        let d = mqtt_config("b1", "broker.local", &None);
        assert_eq!(d.broker_port, 1883);
        assert_eq!(d.subscribe_topics, vec!["#"]);
        assert_eq!((d.username, d.password), (None, None));
        assert_eq!(d.client_id, "clasp-bridge-b1");
        assert_eq!((d.qos, d.keep_alive_secs), (0, 60));
        let blank = mqtt_config("b1", "h:1", &Some(json!({"username": "", "client_id": ""})));
        assert_eq!(
            (blank.username, blank.client_id.as_str()),
            (None, "clasp-bridge-b1")
        );
    }
}
