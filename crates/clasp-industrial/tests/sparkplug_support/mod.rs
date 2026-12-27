//! Helpers for the Sparkplug tests: what the gateway sent, and an edge
//! node (srad's) to talk to.

#![allow(dead_code)]

use clasp_bridge::BridgeEvent;
use clasp_core::{Message, SetMessage, Value};
use clasp_industrial::sparkplug::mqtt;
use rumqttc::MqttOptions;
use srad_eon::simple_manager::{SimpleManagerMetric, SimpleMetricBuilder, SimpleMetricManager};
use srad_eon::{DeviceHandle, EoNBuilder, NodeHandle};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub struct Seen {
    pub events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
    pub announced: Vec<String>,
}

impl Seen {
    pub fn new(events: mpsc::Receiver<BridgeEvent>) -> Seen {
        Seen {
            events,
            values: HashMap::new(),
            announced: vec![],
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
                    Message::Announce(a) => {
                        self.announced = a.signals.into_iter().map(|s| s.address).collect();
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn get(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    pub fn status(&self, field: &str) -> Option<Value> {
        self.status_at("/plant", field)
    }

    /// A field of the status a gateway with `namespace` sent.
    pub fn status_at(&self, namespace: &str, field: &str) -> Option<Value> {
        match self.values.get(&format!("{namespace}/_status")) {
            Some(Value::Map(map)) => map.get(field).cloned(),
            _ => None,
        }
    }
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

/// An edge node Plant/Line1 with Temp and a writable Setpoint, and a device
/// Pump1 with Speed. Returns the task running it and the handles to update
/// its metrics.
pub struct Edge {
    pub task: JoinHandle<()>,
    pub node: NodeHandle,
    pub temp: SimpleManagerMetric<f64, NodeHandle>,
    pub manager: SimpleMetricManager<NodeHandle>,
    pub pump: DeviceHandle,
}

pub fn edge(port: u16) -> Edge {
    let (tell, _) = tokio::sync::mpsc::unbounded_channel();
    let options = MqttOptions::new("edge-line1", "127.0.0.1", port);
    let (event_loop, client) = mqtt::connect(options, "edge".into(), tell);
    let manager = SimpleMetricManager::new();
    let temp = manager
        .register_metric(SimpleMetricBuilder::new("Temp", 21.5f64))
        .unwrap();
    manager
        .register_metric(
            SimpleMetricBuilder::new("Setpoint", 500i32).with_cmd_handler(
                |manager: SimpleMetricManager<NodeHandle>, metric, value: Option<i32>| async move {
                    if let Some(v) = value {
                        let _ = manager.publish_metric(metric.update(|x| *x = v)).await;
                    }
                },
            ),
        )
        .unwrap();
    let (eon, node) = EoNBuilder::new(event_loop, client)
        .with_group_id("Plant")
        .with_node_id("Line1")
        .with_metric_manager(manager.clone())
        .build()
        .unwrap();
    let pump_metrics = SimpleMetricManager::<DeviceHandle>::new();
    pump_metrics
        .register_metric(SimpleMetricBuilder::new("Speed", 1450.5f32))
        .unwrap();
    let pump = node.register_device("Pump1", pump_metrics).unwrap();
    pump.enable();
    let task = tokio::spawn(eon.run());
    Edge {
        task,
        node,
        temp,
        manager,
        pump,
    }
}
