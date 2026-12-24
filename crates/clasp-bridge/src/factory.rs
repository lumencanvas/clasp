//! Build any bridge from a protocol name, an address and JSON options.
//!
//! The bridge service (the Bridge app's backend) and `clasp bridge` both
//! create bridges here, so a protocol takes the same options everywhere.

#[allow(unused_imports)]
use crate::{Bridge, BridgeError, Result};

#[cfg(feature = "artnet")]
use crate::{ArtNetBridge, ArtNetBridgeConfig};

mod addressing;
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
    let options = Options(extra_config.as_ref());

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
                namespace: addressing::namespace(options, "/osc")?,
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
                namespace: addressing::namespace(options, "/midi")?,
                device_name: "default".to_string(),
            };
            Box::new(MidiBridge::new(config))
        }

        #[cfg(feature = "artnet")]
        "artnet" => {
            let universes = addressing::artnet_universes(options)?;

            let config = ArtNetBridgeConfig {
                bind_addr: source_addr.clone(),
                remote_addr: if target == "artnet" {
                    Some(target_addr.clone())
                } else {
                    None
                },
                universes,
                namespace: addressing::namespace(options, "/artnet")?,
            };
            Box::new(ArtNetBridge::new(config))
        }

        #[cfg(feature = "dmx")]
        "dmx" => {
            let universe = options.u16("universe")?.unwrap_or(0);

            // "enttec-pro", "open-dmx", "ftdi" or "virtual". Configs from
            // before the interface was chosen get virtual output, as before.
            let interface_name = options
                .text("interface")?
                .unwrap_or_else(|| "virtual".to_string());
            let interface_type = DmxInterfaceType::from_name(&interface_name).ok_or_else(|| {
                BridgeError::Other(format!("Unknown DMX interface: {}", interface_name))
            })?;
            let refresh_rate = options.number("refresh_rate")?.unwrap_or(40.0);

            let config = DmxBridgeConfig {
                port: Some(source_addr.clone()),
                interface_type,
                universe,
                namespace: addressing::namespace(options, "/dmx")?,
                refresh_rate,
            };
            Box::new(DmxBridge::new(config))
        }

        #[cfg(feature = "mqtt")]
        "mqtt" => Box::new(mqtt_bridge(&id, &source_addr, options)?),

        #[cfg(feature = "websocket")]
        "websocket" => {
            let mode_str = options
                .string("mode")?
                .unwrap_or_else(|| "server".to_string());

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
                namespace: addressing::namespace(options, "/ws")?,
            };
            Box::new(WebSocketBridge::new(config))
        }

        #[cfg(feature = "http")]
        "http" => {
            let base_path = options
                .string("base_path")?
                .unwrap_or_else(|| "/api".to_string());
            let cors = options.flag("cors")?.unwrap_or(true);
            let cors_origins = options.strings("cors_origins")?.unwrap_or_default();
            let auth_token = options.string("token")?;
            let allow_unauthenticated = options.flag("allow_unauthenticated")?.unwrap_or(false);

            let config = HttpBridgeConfig {
                mode: HttpMode::Server,
                url: source_addr.clone(),
                endpoints: vec![],
                cors_enabled: cors,
                cors_origins,
                auth_token,
                allow_unauthenticated,
                base_path,
                timeout_secs: 30,
                namespace: addressing::namespace(options, "/http")?,
                poll_interval_ms: 0,
                poll_endpoints: vec![],
            };
            Box::new(HttpBridge::new(config))
        }

        #[cfg(feature = "socketio")]
        "socketio" => {
            let sio_namespace = options
                .string("sio_namespace")?
                .unwrap_or_else(|| "/".to_string());
            let events = options
                .strings("events")?
                .unwrap_or_else(|| vec!["message".to_string()]);
            let auth = options.get("auth").cloned();

            let config = SocketIOBridgeConfig {
                url: source_addr.clone(),
                sio_namespace,
                events,
                auth,
                reconnect: true,
                namespace: addressing::namespace(options, "/socketio")?,
            };
            Box::new(SocketIOBridge::new(config))
        }

        #[cfg(feature = "sacn")]
        "sacn" => {
            let mode = match options.string("mode")?.as_deref() {
                Some("sender") => SacnMode::Sender,
                Some("bidirectional") => SacnMode::Bidirectional,
                _ => SacnMode::Receiver,
            };
            // `universes` (a list, or one number), else `universe`, else 1.
            let universes = match options.u16s("universes")? {
                Some(list) => list,
                None => vec![options.u16("universe")?.unwrap_or(1)],
            };
            let priority = options
                .whole("priority")?
                .map(|n| n.min(u8::MAX as u64) as u8)
                .unwrap_or(100);
            let source_name = options
                .text("source_name")?
                .unwrap_or_else(|| "CLASP sACN Bridge".to_string());
            let multicast = options.flag("multicast")?.unwrap_or(true);
            let unicast_destinations = options.strings("unicast_destinations")?.unwrap_or_default();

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
                namespace: addressing::namespace(options, "/sacn")?,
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

/// Bridge options as the app, a JSON file or `-o key=value` wrote them.
///
/// The writers disagree on types, so reading is lenient: a string option
/// also takes a number or a bool (as its text), a number option also takes
/// a numeric string, a flag also takes "true" or "false", and a list option
/// also takes a single value as a list of one. Null, and a blank string for
/// a number or a flag, are the same as leaving the option out. A value that
/// still does not fit is an error that names the option.
#[derive(Debug, Clone, Copy)]
pub struct Options<'a>(pub Option<&'a serde_json::Value>);

#[allow(dead_code)]
impl<'a> Options<'a> {
    /// The raw value of an option that is present and not null.
    pub fn get(self, key: &str) -> Option<&'a serde_json::Value> {
        self.0.and_then(|o| o.get(key)).filter(|v| !v.is_null())
    }

    /// A string option. Numbers and bools give their text.
    pub fn string(self, key: &str) -> Result<Option<String>> {
        self.get(key)
            .map(|v| text_of(v).ok_or_else(|| bad_option(key, "text", v)))
            .transpose()
    }

    /// A string option that is not empty.
    pub fn text(self, key: &str) -> Result<Option<String>> {
        Ok(self.string(key)?.filter(|s| !s.is_empty()))
    }

    /// A number option. Numeric strings are numbers.
    pub fn number(self, key: &str) -> Result<Option<f64>> {
        self.scalar(key)
            .map(|v| number_of(v).ok_or_else(|| bad_option(key, "a number", v)))
            .transpose()
    }

    /// A whole number option, 0 or more.
    pub fn whole(self, key: &str) -> Result<Option<u64>> {
        self.scalar(key)
            .map(|v| whole_of(v).ok_or_else(|| bad_option(key, "a whole number", v)))
            .transpose()
    }

    /// A whole number option from 0 to 65535.
    pub fn u16(self, key: &str) -> Result<Option<u16>> {
        self.scalar(key)
            .map(|v| u16_of(v).ok_or_else(|| bad_option(key, "a whole number from 0 to 65535", v)))
            .transpose()
    }

    /// A flag. "true" and "false" are flags.
    pub fn flag(self, key: &str) -> Result<Option<bool>> {
        self.scalar(key)
            .map(|v| match v {
                serde_json::Value::Bool(b) => Ok(*b),
                serde_json::Value::String(s) if s.trim().eq_ignore_ascii_case("true") => Ok(true),
                serde_json::Value::String(s) if s.trim().eq_ignore_ascii_case("false") => Ok(false),
                _ => Err(bad_option(key, "true or false", v)),
            })
            .transpose()
    }

    /// A list of strings; one string is a list of one.
    pub fn strings(self, key: &str) -> Result<Option<Vec<String>>> {
        self.list(key)
            .map(|items| {
                items
                    .into_iter()
                    .map(|v| text_of(v).ok_or_else(|| bad_option(key, "a list of text", v)))
                    .collect()
            })
            .transpose()
    }

    /// A list of numbers from 0 to 65535; one number is a list of one.
    pub fn u16s(self, key: &str) -> Result<Option<Vec<u16>>> {
        self.list(key)
            .map(|items| {
                items
                    .into_iter()
                    .map(|v| {
                        u16_of(v).ok_or_else(|| {
                            bad_option(key, "a list of whole numbers from 0 to 65535", v)
                        })
                    })
                    .collect()
            })
            .transpose()
    }

    /// A value for a number or a flag: a blank string is no value.
    fn scalar(self, key: &str) -> Option<&'a serde_json::Value> {
        self.get(key)
            .filter(|v| !matches!(v, serde_json::Value::String(s) if s.trim().is_empty()))
    }

    fn list(self, key: &str) -> Option<Vec<&'a serde_json::Value>> {
        self.get(key).map(|v| match v {
            serde_json::Value::Array(items) => items.iter().collect(),
            one => vec![one],
        })
    }
}

fn text_of(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn number_of(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// 2, 2.0 and "2" are 2; 2.5, -1 and "two" are not whole numbers.
fn whole_of(v: &serde_json::Value) -> Option<u64> {
    if let serde_json::Value::Number(n) = v {
        if let Some(u) = n.as_u64() {
            return Some(u);
        }
    }
    if let serde_json::Value::String(s) = v {
        if let Ok(u) = s.trim().parse::<u64>() {
            return Some(u);
        }
    }
    number_of(v)
        .filter(|f| *f >= 0.0 && f.fract() == 0.0 && *f <= u64::MAX as f64)
        .map(|f| f as u64)
}

fn u16_of(v: &serde_json::Value) -> Option<u16> {
    whole_of(v).and_then(|u| u16::try_from(u).ok())
}

fn bad_option(key: &str, wanted: &str, got: &serde_json::Value) -> BridgeError {
    BridgeError::Other(format!("Option {} must be {}, not {}", key, wanted, got))
}

/// An MQTT broker address, parsed by [`mqtt_broker`].
#[cfg(feature = "mqtt")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MqttBroker {
    pub host: String,
    pub port: u16,
    /// Connect over TLS.
    pub tls: bool,
}

/// The MQTT broker from `host`, `host:port`, `[v6]:port` or the same with a
/// scheme in front. `mqtt://` and `tcp://` (or no scheme) connect over plain
/// TCP, port 1883 by default; `mqtts://`, `ssl://` and `tls://` over TLS,
/// port 8883 by default. MQTT over WebSocket is not supported.
#[cfg(feature = "mqtt")]
pub fn mqtt_broker(addr: &str) -> Result<MqttBroker> {
    let addr = addr.trim();
    let (rest, tls) = match addr.split_once("://") {
        None => (addr, false),
        Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
            "mqtt" | "tcp" => (rest, false),
            "mqtts" | "ssl" | "tls" | "mqtt+ssl" => (rest, true),
            "ws" | "wss" => {
                return Err(BridgeError::Other(format!(
                    "MQTT over WebSocket ({}) is not supported by this bridge; use \
                     the broker's TCP listener (mqtt:// or mqtts://)",
                    addr
                )))
            }
            _ => {
                return Err(BridgeError::Other(format!(
                    "Unsupported MQTT broker address {}: use host:port or mqtt://host:port",
                    addr
                )))
            }
        },
    };
    let rest = rest.trim_end_matches('/');
    let default_port = if tls { 8883 } else { 1883 };
    let bad_port = |port: &str| {
        BridgeError::Other(format!("MQTT broker port must be 1 to 65535, not {}", port))
    };
    let port_of = |port: &str| match port.parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(bad_port(port)),
    };
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (host, after) = v6
            .split_once(']')
            .ok_or_else(|| BridgeError::Other(format!("Bad MQTT broker address {}", addr)))?;
        match after.strip_prefix(':') {
            Some(port) => (host, port_of(port)?),
            None if after.is_empty() => (host, default_port),
            None => {
                return Err(BridgeError::Other(format!(
                    "Bad MQTT broker address {}",
                    addr
                )))
            }
        }
    } else {
        match rest.rsplit_once(':') {
            // More than one colon: a bare IPv6 address, no port.
            Some((host, _)) if host.contains(':') => (rest, default_port),
            Some((host, port)) => (host, port_of(port)?),
            None => (rest, default_port),
        }
    };
    if host.is_empty() {
        return Err(BridgeError::Other(
            "MQTT needs a broker address (host or host:port)".to_string(),
        ));
    }
    Ok(MqttBroker {
        host: host.to_string(),
        port,
        tls,
    })
}

/// The MQTT bridge for `addr` (see [`mqtt_broker`]) and the options of
/// [`mqtt_config`], plus `tls_ca`: a PEM file with the CA certificates to
/// trust for a TLS broker instead of the platform's.
#[cfg(feature = "mqtt")]
fn mqtt_bridge(id: &str, source_addr: &str, options: Options) -> Result<MqttBridge> {
    let broker = mqtt_broker(source_addr)?;
    let bridge = MqttBridge::new(mqtt_config(id, source_addr, options)?);
    match (broker.tls, options.text("tls_ca")?) {
        (false, None) => Ok(bridge),
        (false, Some(_)) => Err(BridgeError::Other(
            "Option tls_ca needs a TLS broker address (mqtts://host)".to_string(),
        )),
        (true, None) => Ok(bridge.with_tls()),
        (true, Some(path)) => {
            let pem = std::fs::read(&path).map_err(|e| {
                BridgeError::Other(format!("Cannot read tls_ca file {}: {}", path, e))
            })?;
            Ok(bridge.with_tls_ca(pem))
        }
    }
}

/// The MQTT bridge's config: `addr` is the broker (see [`mqtt_broker`]);
/// options are `topics` (a list, or one topic), `username`, `password`,
/// `client_id`, `qos` and `keep_alive`. A username with no password logs in
/// with the username only.
#[cfg(feature = "mqtt")]
fn mqtt_config(id: &str, source_addr: &str, options: Options) -> Result<MqttBridgeConfig> {
    let broker = mqtt_broker(source_addr)?;
    Ok(MqttBridgeConfig {
        broker_host: broker.host,
        broker_port: broker.port,
        client_id: options
            .text("client_id")?
            .unwrap_or_else(|| format!("clasp-bridge-{}", id)),
        username: options.text("username")?,
        password: options.text("password")?,
        subscribe_topics: options
            .strings("topics")?
            .unwrap_or_else(|| vec!["#".to_string()]),
        qos: options.whole("qos")?.map(|q| q.min(2) as u8).unwrap_or(0),
        keep_alive_secs: options
            .whole("keep_alive")?
            .filter(|k| *k > 0)
            .map(|k| k.min(u16::MAX as u64) as u16)
            .unwrap_or(60),
        namespace: addressing::namespace(options, "/mqtt")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_take_the_types_other_writers_use() {
        let o = json!({
            "name": 42, "on": "true", "off": false, "rate": "44.5", "count": "3",
            "whole_float": 2.0, "one_topic": "a/#", "many": ["a", 7], "blank": "",
            "nothing": null, "universes": 3, "bad": "x", "neg": -1, "big": 70000
        });
        let o = Options(Some(&o));
        assert_eq!(o.string("name").unwrap().as_deref(), Some("42"));
        assert_eq!(o.flag("on").unwrap(), Some(true));
        assert_eq!(o.flag("off").unwrap(), Some(false));
        assert_eq!(o.number("rate").unwrap(), Some(44.5));
        assert_eq!(o.whole("count").unwrap(), Some(3));
        assert_eq!(o.whole("whole_float").unwrap(), Some(2));
        assert_eq!(
            o.strings("one_topic").unwrap(),
            Some(vec!["a/#".to_string()])
        );
        assert_eq!(
            o.strings("many").unwrap(),
            Some(vec!["a".to_string(), "7".to_string()])
        );
        assert_eq!(o.u16s("universes").unwrap(), Some(vec![3]));
        // Blank and null are no value; a missing option is no value.
        assert_eq!(o.whole("blank").unwrap(), None);
        assert_eq!(o.flag("blank").unwrap(), None);
        assert_eq!(o.text("blank").unwrap(), None);
        assert_eq!(o.string("nothing").unwrap(), None);
        assert_eq!(o.number("missing").unwrap(), None);
        // What still does not fit is an error naming the option.
        let err = o.number("bad").unwrap_err().to_string();
        assert!(err.contains("bad"), "{err}");
        assert!(o.flag("bad").is_err());
        assert!(o.whole("neg").is_err());
        assert!(o.whole("rate").is_err());
        assert!(o.u16("big").is_err());
        assert_eq!(Options(None).string("name").unwrap(), None);
    }

    #[cfg(feature = "dmx")]
    #[test]
    fn dmx_reads_numeric_strings() {
        let spec = |options: serde_json::Value| BridgeSpec {
            id: "d".into(),
            protocol: "dmx".into(),
            addr: "virtual".into(),
            options: Some(options),
            ..Default::default()
        };
        assert!(create_bridge(spec(json!({"universe": "2", "refresh_rate": "30"}))).is_ok());
        assert!(create_bridge(spec(json!({"universe": "two"}))).is_err());
    }

    #[cfg(feature = "sacn")]
    #[test]
    fn sacn_takes_one_universe_or_a_list() {
        let spec = |options: serde_json::Value| BridgeSpec {
            id: "s".into(),
            protocol: "sacn".into(),
            options: Some(options),
            ..Default::default()
        };
        assert!(create_bridge(spec(json!({"universes": "3"}))).is_ok());
        assert!(create_bridge(spec(json!({"universe": 3}))).is_ok());
        assert!(create_bridge(spec(json!({"universes": [1, "2"], "multicast": "false"}))).is_ok());
        assert!(create_bridge(spec(json!({"universes": [70000]}))).is_err());
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn mqtt_takes_credentials_and_session_options() {
        let c = mqtt_config(
            "b1",
            "broker.local:8883",
            Options(Some(&json!({
                "topics": ["a/#"], "username": "u", "password": "p",
                "client_id": "mine", "qos": 7, "keep_alive": 30
            }))),
        )
        .unwrap();
        assert_eq!(
            (c.broker_host.as_str(), c.broker_port),
            ("broker.local", 8883)
        );
        assert_eq!(c.subscribe_topics, vec!["a/#"]);
        assert_eq!(c.username.as_deref(), Some("u"));
        assert_eq!(c.password.as_deref(), Some("p"));
        assert_eq!(c.client_id, "mine");
        assert_eq!((c.qos, c.keep_alive_secs), (2, 30));

        let d = mqtt_config("b1", "broker.local", Options(None)).unwrap();
        assert_eq!(d.broker_port, 1883);
        assert_eq!(d.subscribe_topics, vec!["#"]);
        assert_eq!((d.username, d.password), (None, None));
        assert_eq!(d.client_id, "clasp-bridge-b1");
        assert_eq!((d.qos, d.keep_alive_secs), (0, 60));
        let blank = mqtt_config(
            "b1",
            "h:1",
            Options(Some(&json!({"username": "", "client_id": ""}))),
        )
        .unwrap();
        assert_eq!(
            (blank.username, blank.client_id.as_str()),
            (None, "clasp-bridge-b1")
        );
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn mqtt_tls_ca_needs_a_tls_broker_and_a_readable_file() {
        let ca = |v: &str| json!({ "tls_ca": v });
        let err = |addr: &str, opts: &serde_json::Value| {
            mqtt_bridge("b1", addr, Options(Some(opts)))
                .err()
                .expect("an error")
                .to_string()
        };
        assert!(err("broker", &ca("/x.pem")).contains("TLS broker"));
        assert!(err("mqtts://broker", &ca("/no/such/ca.pem")).contains("Cannot read"));

        let dir = std::env::temp_dir().join(format!("clasp-ca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ca.pem");
        std::fs::write(&file, "pem").unwrap();
        let opts = ca(file.to_str().unwrap());
        assert!(mqtt_bridge("b1", "mqtts://broker", Options(Some(&opts))).is_ok());
        assert!(mqtt_bridge("b1", "mqtts://broker", Options(None)).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn mqtt_options_from_the_cli_and_a_single_topic() {
        // `-o qos=1 -o topics=sensors/# -o client_id=7 -o password=` as text.
        let c = mqtt_config(
            "b1",
            "mqtt://broker.local:1884/",
            Options(Some(&json!({
                "topics": "sensors/#", "qos": "1", "keep_alive": "15",
                "client_id": 7, "username": "u", "password": ""
            }))),
        )
        .unwrap();
        assert_eq!(
            (c.broker_host.as_str(), c.broker_port),
            ("broker.local", 1884)
        );
        assert_eq!(c.subscribe_topics, vec!["sensors/#"]);
        assert_eq!((c.qos, c.keep_alive_secs), (1, 15));
        assert_eq!(c.client_id, "7");
        // A username with an empty password logs in with the username only.
        assert_eq!(
            (c.username.as_deref(), c.password.as_deref()),
            (Some("u"), None)
        );
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn mqtt_broker_addresses() {
        let ok = |a: &str| {
            let b = mqtt_broker(a).unwrap();
            (b.host, b.port, b.tls)
        };
        assert_eq!(ok("broker"), ("broker".to_string(), 1883, false));
        assert_eq!(ok("tcp://broker:1999"), ("broker".to_string(), 1999, false));
        assert_eq!(ok("[::1]:1999"), ("::1".to_string(), 1999, false));
        assert_eq!(ok("::1"), ("::1".to_string(), 1883, false));
        assert_eq!(ok("mqtts://broker"), ("broker".to_string(), 8883, true));
        assert_eq!(ok("ssl://broker:9000"), ("broker".to_string(), 9000, true));
        assert_eq!(ok("tls://[::1]"), ("::1".to_string(), 8883, true));
        assert!(mqtt_broker("wss://broker").is_err());
        assert!(mqtt_broker("broker:port").is_err());
        assert!(mqtt_broker("").is_err());
        assert!(mqtt_broker("http://broker").is_err());
    }
}
