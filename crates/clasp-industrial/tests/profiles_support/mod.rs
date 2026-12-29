//! Helpers for the MQTT profile tests: what the gateway sent, and a plain
//! MQTT client to play the software (Zigbee2MQTT, ChirpStack, Z-Wave JS
//! UI) on the test broker.

#![allow(dead_code)]

use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, SignalDefinition, Value};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

/// What the gateway sent the router.
pub struct Seen {
    pub events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
    /// Events, in order.
    pub fired: Vec<(String, Value)>,
    pub announced: Vec<SignalDefinition>,
    pub namespace: String,
}

impl Seen {
    pub fn new(events: mpsc::Receiver<BridgeEvent>, namespace: &str) -> Seen {
        Seen {
            events,
            values: HashMap::new(),
            fired: vec![],
            announced: vec![],
            namespace: namespace.into(),
        }
    }

    pub async fn until(&mut self, what: &str, check: impl Fn(&Seen) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                panic!("waited for {what}; have {:#?}", self.values);
            };
            let BridgeEvent::ToClasp(message) = event else {
                continue;
            };
            let messages = match *message {
                Message::Bundle(bundle) => bundle.messages,
                other => vec![other],
            };
            for message in messages {
                match message {
                    Message::Set(set) => {
                        self.values.insert(set.address, set.value);
                    }
                    Message::Publish(p) => {
                        self.fired.push((p.address, p.value.unwrap_or(Value::Null)));
                    }
                    Message::Announce(a) => self.announced = a.signals,
                    _ => {}
                }
            }
        }
    }

    pub fn get(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    pub fn is(&self, address: &str, value: Value) -> bool {
        self.get(address) == Some(&value)
    }

    pub fn quality(&self, point: &str) -> Option<&Value> {
        self.values
            .get(&format!("{}/_quality/{point}", self.namespace))
            .filter(|v| **v != Value::Null)
    }

    pub fn status(&self, field: &str) -> Option<Value> {
        match self.values.get(&format!("{}/_status", self.namespace)) {
            Some(Value::Map(map)) => map.get(field).cloned(),
            _ => None,
        }
    }

    pub fn last_write(&self, field: &str) -> Option<Value> {
        match self.status("last_write") {
            Some(Value::Map(map)) => map.get(field).cloned(),
            _ => None,
        }
    }

    pub fn announced(&self, address: &str) -> Option<&SignalDefinition> {
        self.announced.iter().find(|s| s.address == address)
    }
}

pub fn text(s: &str) -> Value {
    Value::String(s.into())
}

pub fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// A started gateway for `protocol` on the broker at `port`.
pub async fn gateway(
    protocol: &str,
    port: u16,
    options: Json,
) -> (Box<dyn Bridge>, mpsc::Receiver<BridgeEvent>) {
    let mut gateway = clasp_industrial::create_bridge(BridgeSpec {
        id: "test".into(),
        protocol: protocol.into(),
        addr: format!("127.0.0.1:{port}"),
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let events = gateway.start().await.unwrap();
    (gateway, events)
}

/// The other software: publishes, and hears what is sent to it.
pub struct Peer {
    pub client: AsyncClient,
    pub heard: mpsc::UnboundedReceiver<(String, Json)>,
}

impl Peer {
    /// A client on the broker at `port`, subscribed to `filters`.
    pub async fn start(port: u16, id: &str, filters: &[&str]) -> Peer {
        let options = MqttOptions::new(id, "127.0.0.1", port);
        let (client, mut events) = AsyncClient::new(options, 64);
        for filter in filters {
            client.subscribe(*filter, QoS::AtLeastOnce).await.unwrap();
        }
        let (tell, heard) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok(event) = events.poll().await {
                if let Event::Incoming(Packet::Publish(p)) = event {
                    let json = serde_json::from_slice(&p.payload).unwrap_or(Json::Null);
                    if tell.send((p.topic, json)).is_err() {
                        return;
                    }
                }
            }
        });
        Peer { client, heard }
    }

    pub async fn say(&self, topic: &str, body: &Json, retain: bool) {
        self.client
            .publish(topic, QoS::AtLeastOnce, retain, body.to_string())
            .await
            .unwrap();
    }

    /// The next message on `topic`.
    pub async fn hear(&mut self, topic: &str) -> Json {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let Ok(Some((at, body))) = tokio::time::timeout_at(deadline, self.heard.recv()).await
            else {
                panic!("heard nothing on {topic}");
            };
            if at == topic {
                return body;
            }
        }
    }

    /// Whether anything comes on `topic` within `wait`.
    pub async fn quiet(&mut self, topic: &str, wait: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(Some((at, _))) = tokio::time::timeout_at(deadline, self.heard.recv()).await {
            if at == topic {
                return false;
            }
        }
        true
    }
}
