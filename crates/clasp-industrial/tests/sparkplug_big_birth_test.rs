//! A birth far bigger than MQTT clients allow by default (10 KiB in
//! rumqttc) comes through whole: an Ignition node with a few hundred tags
//! and their properties sends one.

#![cfg(feature = "sparkplug")]

mod broker;
mod sparkplug_support;

use broker::Broker;
use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use clasp_industrial::sparkplug::mqtt;
use rumqttc::MqttOptions;
use serde_json::json;
use sparkplug_support::Seen;
use srad_eon::simple_manager::{SimpleMetricBuilder, SimpleMetricManager};
use srad_eon::{EoNBuilder, NodeHandle};

const TAGS: usize = 1500;

#[tokio::test]
async fn a_big_birth_comes_through() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut gateway = clasp_industrial::create_bridge(BridgeSpec {
        id: "plant".into(),
        protocol: "sparkplug".into(),
        addr: format!("127.0.0.1:{}", broker.port),
        options: Some(json!({"namespace": "/plant"})),
        ..Default::default()
    })
    .unwrap();
    let mut seen = Seen::new(gateway.start().await.unwrap());
    seen.until("up", |s| {
        s.status("state") == Some(Value::String("up".into()))
    })
    .await;

    let (tell, _) = tokio::sync::mpsc::unbounded_channel();
    let mut options = MqttOptions::new("edge-big", "127.0.0.1", broker.port);
    options.set_max_packet_size(1 << 24, 1 << 24);
    let (event_loop, client) = mqtt::connect(options, "edge".into(), tell);
    let manager = SimpleMetricManager::<NodeHandle>::new();
    for i in 0..TAGS {
        manager
            .register_metric(SimpleMetricBuilder::new(
                format!("Area{}/Machine{}/Temperature_{i}", i / 100, i / 10),
                i as f64,
            ))
            .unwrap();
    }
    let (eon, _node) = EoNBuilder::new(event_loop, client)
        .with_group_id("Plant")
        .with_node_id("Big")
        .with_metric_manager(manager)
        .build()
        .unwrap();
    let task = tokio::spawn(eon.run());

    let last = format!(
        "/plant/Plant/Big/Area{}/Machine{}/Temperature_{}",
        (TAGS - 1) / 100,
        (TAGS - 1) / 10,
        TAGS - 1
    );
    seen.until("every tag", |s| s.get(&last).is_some()).await;
    // Every node has Node Control/Rebirth as well.
    assert_eq!(seen.status("points"), Some(Value::Int(TAGS as i64 + 1)));
    assert_eq!(seen.status("nodes"), Some(Value::Int(1)));

    task.abort();
    gateway.stop().await.unwrap();
    broker.stop();
}
