//! MQTT Bridge for CLASP
//!
//! Provides bidirectional bridging between MQTT and CLASP protocols.
//! Supports MQTT 3.1.1 and 5.0 via rumqttc.

use crate::{Bridge, BridgeConfig, BridgeError, BridgeEvent, Result};
use async_trait::async_trait;
use clasp_core::{Message, SetMessage, Value};
use parking_lot::Mutex;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS as MqttQoS};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

/// MQTT Bridge configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MqttBridgeConfig {
    /// MQTT broker URL (e.g., "localhost:1883")
    pub broker_host: String,
    /// MQTT broker port
    pub broker_port: u16,
    /// Client ID for MQTT connection
    pub client_id: String,
    /// Optional username for authentication
    #[serde(default)]
    pub username: Option<String>,
    /// Optional password for authentication
    #[serde(default)]
    pub password: Option<String>,
    /// Topics to subscribe to
    #[serde(default)]
    pub subscribe_topics: Vec<String>,
    /// QoS level (0, 1, or 2)
    #[serde(default)]
    pub qos: u8,
    /// Keep alive interval in seconds
    #[serde(default = "default_keep_alive")]
    pub keep_alive_secs: u16,
    /// CLASP namespace prefix
    #[serde(default = "default_namespace")]
    pub namespace: String,
}

fn default_keep_alive() -> u16 {
    60
}

fn default_namespace() -> String {
    "/mqtt".to_string()
}

impl Default for MqttBridgeConfig {
    fn default() -> Self {
        Self {
            broker_host: "localhost".to_string(),
            broker_port: 1883,
            client_id: format!(
                "clasp-{}",
                uuid::Uuid::new_v4().to_string().split('-').next().unwrap()
            ),
            username: None,
            password: None,
            subscribe_topics: vec!["#".to_string()],
            qos: 0,
            keep_alive_secs: 60,
            namespace: "/mqtt".to_string(),
        }
    }
}

/// MQTT Bridge implementation
pub struct MqttBridge {
    config: BridgeConfig,
    mqtt_config: MqttBridgeConfig,
    client: Option<AsyncClient>,
    running: Arc<Mutex<bool>>,
    tls: Option<MqttTls>,
}

/// Which certificates a TLS broker connection trusts.
#[derive(Debug, Clone)]
enum MqttTls {
    /// The platform's root certificates.
    Platform,
    /// Only the CA certificates in this PEM.
    Ca(Vec<u8>),
}

impl MqttBridge {
    /// Create a new MQTT bridge
    pub fn new(mqtt_config: MqttBridgeConfig) -> Self {
        let config = BridgeConfig {
            name: "MQTT Bridge".to_string(),
            protocol: "mqtt".to_string(),
            bidirectional: true,
            ..Default::default()
        };

        Self {
            config,
            mqtt_config,
            client: None,
            running: Arc::new(Mutex::new(false)),
            tls: None,
        }
    }

    /// Connect to the broker over TLS, trusting the platform's root
    /// certificates. Brokers on TLS usually listen on port 8883.
    pub fn with_tls(mut self) -> Self {
        self.tls = Some(MqttTls::Platform);
        self
    }

    /// Connect to the broker over TLS, trusting only the CA certificates in
    /// `pem` (for a broker with a private or self-signed certificate).
    pub fn with_tls_ca(mut self, pem: Vec<u8>) -> Self {
        self.tls = Some(MqttTls::Ca(pem));
        self
    }

    /// Convert MQTT topic to CLASP address
    #[allow(dead_code)]
    fn topic_to_address(&self, topic: &str) -> String {
        format!("{}/{}", self.mqtt_config.namespace, topic)
    }

    /// Convert CLASP address to MQTT topic
    fn address_to_topic(&self, address: &str) -> String {
        address
            .strip_prefix(&self.mqtt_config.namespace)
            .unwrap_or(address)
            .trim_start_matches('/')
            .to_string()
    }

    /// Parse MQTT QoS level
    fn parse_qos(qos: u8) -> MqttQoS {
        match qos {
            0 => MqttQoS::AtMostOnce,
            1 => MqttQoS::AtLeastOnce,
            _ => MqttQoS::ExactlyOnce,
        }
    }

    /// Parse incoming MQTT payload to CLASP Value
    fn parse_payload(payload: &[u8]) -> Value {
        if let Ok(text) = std::str::from_utf8(payload) {
            // Try JSON
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
                return Self::json_to_value(json);
            }
            // Try as number
            if let Ok(f) = text.parse::<f64>() {
                return Value::Float(f);
            }
            // Try as bool
            if text == "true" {
                return Value::Bool(true);
            }
            if text == "false" {
                return Value::Bool(false);
            }
            // Return as string
            return Value::String(text.to_string());
        }
        Value::Bytes(payload.to_vec())
    }

    /// Convert JSON value to CLASP Value
    fn json_to_value(json: serde_json::Value) -> Value {
        match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else if let Some(f) = n.as_f64() {
                    Value::Float(f)
                } else {
                    Value::Null
                }
            }
            serde_json::Value::String(s) => Value::String(s),
            serde_json::Value::Array(arr) => {
                Value::Array(arr.into_iter().map(Self::json_to_value).collect())
            }
            serde_json::Value::Object(obj) => {
                let map: HashMap<String, Value> = obj
                    .into_iter()
                    .map(|(k, v)| (k, Self::json_to_value(v)))
                    .collect();
                Value::Map(map)
            }
        }
    }

    /// Convert CLASP Value to MQTT payload
    fn value_to_payload(value: &Value) -> Vec<u8> {
        match value {
            Value::Null => b"null".to_vec(),
            Value::Bool(b) => (if *b { "true" } else { "false" }).as_bytes().to_vec(),
            Value::Int(i) => i.to_string().into_bytes(),
            Value::Float(f) => f.to_string().into_bytes(),
            Value::String(s) => s.as_bytes().to_vec(),
            Value::Bytes(b) => b.clone(),
            Value::Array(_) | Value::Map(_) => {
                serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec())
            }
        }
    }
}

/// The largest MQTT packet the bridge takes or sends. rumqttc's own
/// default is 10 KiB, and a bigger message (a retained one in particular,
/// sent again at each subscribe) would drop the connection every time.
const MOST_PACKET: usize = 16 << 20;

/// The connection options for `config`. A username without a password
/// logs in with the username only (brokers that authenticate by client
/// name, or by username with an empty password).
fn mqtt_options(config: &MqttBridgeConfig) -> MqttOptions {
    let mut options = MqttOptions::new(&config.client_id, &config.broker_host, config.broker_port);
    options.set_keep_alive(Duration::from_secs(config.keep_alive_secs as u64));
    options.set_max_packet_size(MOST_PACKET, MOST_PACKET);
    if let Some(user) = &config.username {
        options.set_credentials(user, config.password.as_deref().unwrap_or(""));
    }
    options
}

/// The TLS transport another MQTT client in a host uses to trust a broker
/// as this bridge does: only the CA certificates in `ca_pem` when given,
/// otherwise the platform's roots.
pub fn tls_transport_for(ca_pem: Option<Vec<u8>>) -> Result<rumqttc::Transport> {
    tls_transport(&ca_pem.map_or(MqttTls::Platform, MqttTls::Ca))
}

/// The TLS transport for `tls`. Fails, instead of connecting with no trusted
/// roots, if the platform has no root certificates to offer.
fn tls_transport(tls: &MqttTls) -> Result<rumqttc::Transport> {
    use rumqttc::tokio_rustls::rustls::{self, ClientConfig, RootCertStore};
    // rumqttc builds its CA config with the process-default provider.
    // Binaries that also carry the HTTP client link ring next to aws-lc-rs,
    // and with two linked and none chosen, rustls panics. Choose aws-lc-rs
    // (rumqttc's own) unless the process already chose one.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    match tls {
        MqttTls::Ca(pem) => Ok(rumqttc::Transport::tls(pem.clone(), None, None)),
        MqttTls::Platform => {
            let certs = rustls_native_certs::load_native_certs().map_err(|e| {
                BridgeError::Other(format!(
                    "MQTT over TLS: could not load the system root certificates: {}",
                    e
                ))
            })?;
            let mut roots = RootCertStore::empty();
            let (_added, _ignored) = roots.add_parsable_certificates(certs);
            if roots.is_empty() {
                return Err(BridgeError::Other(
                    "MQTT over TLS: the system has no root certificates; install them \
                     (ca-certificates) or give the broker's CA with the tls_ca option"
                        .to_string(),
                ));
            }
            let provider = rustls::crypto::CryptoProvider::get_default()
                .cloned()
                .unwrap_or_else(|| {
                    std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider())
                });
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| BridgeError::Other(format!("MQTT over TLS: {}", e)))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(rumqttc::Transport::tls_with_config(config.into()))
        }
    }
}

#[async_trait]
impl Bridge for MqttBridge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if *self.running.lock() {
            return Err(BridgeError::Other("Bridge already running".to_string()));
        }

        let mut mqttoptions = mqtt_options(&self.mqtt_config);
        if let Some(tls) = &self.tls {
            mqttoptions.set_transport(tls_transport(tls)?);
        }

        // Create client
        let (client, mut eventloop) = AsyncClient::new(mqttoptions, 100);
        self.client = Some(client.clone());
        *self.running.lock() = true;

        // Subscribe to topics
        let qos = Self::parse_qos(self.mqtt_config.qos);
        for topic in &self.mqtt_config.subscribe_topics {
            client
                .subscribe(topic, qos)
                .await
                .map_err(|e| BridgeError::ConnectionFailed(format!("Subscribe failed: {}", e)))?;
            debug!("MQTT subscribed to: {}", topic);
        }

        let (tx, rx) = mpsc::channel(100);
        let running = self.running.clone();
        let namespace = self.mqtt_config.namespace.clone();
        let broker = format!(
            "{}:{}",
            self.mqtt_config.broker_host, self.mqtt_config.broker_port
        );

        info!("MQTT bridge connecting to {}", broker);

        // Spawn event loop
        tokio::spawn(async move {
            // An outage is reported once, not on every retry; a ConnAck
            // ends it.
            let mut down = false;
            loop {
                if !*running.lock() {
                    break;
                }

                match eventloop.poll().await {
                    Ok(Event::Incoming(Packet::Publish(publish))) => {
                        let topic = publish.topic.clone();
                        let payload = publish.payload.to_vec();

                        debug!("MQTT received: {} ({} bytes)", topic, payload.len());

                        let address = format!("{}/{}", namespace, topic);
                        let value = MqttBridge::parse_payload(&payload);

                        let msg = Message::Set(SetMessage {
                            address,
                            value,
                            revision: None,
                            lock: false,
                            unlock: false,
                            ttl: None,
                        });

                        if tx.send(BridgeEvent::ToClasp(Box::new(msg))).await.is_err() {
                            break;
                        }
                    }
                    Ok(Event::Incoming(Packet::ConnAck(_))) => {
                        info!("MQTT connected to broker");
                        down = false;
                        let _ = tx.send(BridgeEvent::Connected).await;
                    }
                    Ok(Event::Incoming(Packet::Disconnect)) => {
                        warn!("MQTT disconnected from broker");
                        let _ = tx
                            .send(BridgeEvent::Disconnected {
                                reason: Some("Broker disconnect".to_string()),
                            })
                            .await;
                    }
                    Err(e) => {
                        // Logged and reported once per outage; the retries
                        // every 5 seconds after it are quiet.
                        if !down {
                            down = true;
                            error!("MQTT error: {:?}", e);
                            let _ = tx
                                .send(BridgeEvent::Error(broker_problem(&broker, &e)))
                                .await;
                        } else {
                            debug!("MQTT still down: {:?}", e);
                        }
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    _ => {}
                }
            }

            let _ = tx.send(BridgeEvent::Disconnected { reason: None }).await;
        });

        Ok(rx)
    }

    async fn stop(&mut self) -> Result<()> {
        *self.running.lock() = false;
        if let Some(client) = &self.client {
            let _ = client.disconnect().await;
        }
        self.client = None;
        info!("MQTT bridge stopped");
        Ok(())
    }

    async fn send(&self, msg: Message) -> Result<()> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| BridgeError::Other("Not connected".to_string()))?;

        let (address, value) = match &msg {
            Message::Set(set) => (&set.address, &set.value),
            Message::Publish(pub_msg) => {
                if let Some(val) = &pub_msg.value {
                    (&pub_msg.address, val)
                } else {
                    return Ok(());
                }
            }
            _ => return Ok(()),
        };

        let topic = self.address_to_topic(address);
        let payload = Self::value_to_payload(value);
        let qos = Self::parse_qos(self.mqtt_config.qos);

        client
            .publish(&topic, qos, false, payload)
            .await
            .map_err(|e| BridgeError::Other(format!("MQTT publish failed: {}", e)))?;

        debug!("MQTT sent to topic: {}", topic);
        Ok(())
    }

    fn is_running(&self) -> bool {
        *self.running.lock()
    }

    fn namespace(&self) -> &str {
        &self.mqtt_config.namespace
    }
}

/// Why the broker cannot be used, in words for the person who set it up.
pub fn broker_problem(broker: &str, error: &rumqttc::ConnectionError) -> String {
    use rumqttc::{ConnectReturnCode, ConnectionError};
    match error {
        ConnectionError::ConnectionRefused(
            ConnectReturnCode::BadUserNamePassword | ConnectReturnCode::NotAuthorized,
        ) => format!("The MQTT broker at {broker} refused the user name or password"),
        ConnectionError::ConnectionRefused(code) => {
            format!("The MQTT broker at {broker} refused the connection: {code:?}")
        }
        _ => format!("Cannot reach the MQTT broker at {broker}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_bigger_than_10_kib_are_taken() {
        let options = mqtt_options(&MqttBridgeConfig::default());
        assert_eq!(options.max_packet_size(), MOST_PACKET);
    }

    #[test]
    fn a_username_without_a_password_still_logs_in() {
        let config = |username: Option<&str>, password: Option<&str>| MqttBridgeConfig {
            username: username.map(String::from),
            password: password.map(String::from),
            ..Default::default()
        };
        let credentials = |c| mqtt_options(&c).credentials();
        assert_eq!(
            credentials(config(Some("u"), None)),
            Some(rumqttc::Login::new("u", ""))
        );
        assert_eq!(
            credentials(config(Some("u"), Some("p"))),
            Some(rumqttc::Login::new("u", "p"))
        );
        assert_eq!(credentials(config(None, Some("p"))), None);
    }

    #[test]
    fn test_config_default() {
        let config = MqttBridgeConfig::default();
        assert_eq!(config.broker_host, "localhost");
        assert_eq!(config.broker_port, 1883);
        assert_eq!(config.qos, 0);
    }

    #[test]
    fn test_topic_conversion() {
        let config = MqttBridgeConfig::default();
        let bridge = MqttBridge::new(config);

        let address = bridge.topic_to_address("home/sensors/temp");
        assert_eq!(address, "/mqtt/home/sensors/temp");

        let topic = bridge.address_to_topic("/mqtt/home/sensors/temp");
        assert_eq!(topic, "home/sensors/temp");
    }

    #[test]
    fn test_payload_parsing() {
        // JSON object
        let payload = b"{\"value\": 42}";
        let value = MqttBridge::parse_payload(payload);
        assert!(matches!(value, Value::Map(_)));

        // Number
        let payload = b"3.14159";
        let value = MqttBridge::parse_payload(payload);
        assert!(matches!(value, Value::Float(_)));

        // Boolean
        let payload = b"true";
        let value = MqttBridge::parse_payload(payload);
        assert!(matches!(value, Value::Bool(true)));
    }
}
