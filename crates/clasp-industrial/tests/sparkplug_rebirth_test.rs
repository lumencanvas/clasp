//! A gateway that starts after its nodes asks them to rebirth, and one
//! that loses the broker marks everything offline until it is back.

#![cfg(feature = "sparkplug")]

mod broker;
mod sparkplug_support;

use broker::Broker;
use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use serde_json::json;
use sparkplug_support::{edge, Seen};
use srad_eon::simple_manager::SimpleMetricBuilder;
use std::time::Duration;

#[tokio::test]
async fn a_late_gateway_asks_for_a_rebirth_and_rides_out_the_broker() {
    let broker = Broker::start("127.0.0.1:0").await;
    let node = edge(broker.port);
    // The node is born before the gateway is there to hear it.
    tokio::time::sleep(Duration::from_millis(300)).await;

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

    // Data from a node the gateway has not seen born: it asks for a
    // rebirth, and the birth brings every metric.
    let ticker = {
        let manager = node.manager.clone();
        let temp = node.temp.clone();
        tokio::spawn(async move {
            let mut t = 30.0;
            loop {
                t += 0.5;
                let _ = manager.publish_metric(temp.update(|x| *x = t)).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    };
    seen.until("the rebirth", |s| {
        s.get("/plant/Plant/Line1/Setpoint") == Some(&Value::Int(500))
            && s.get("/plant/Plant/Line1/Pump1/Speed").is_some()
    })
    .await;

    // The broker drops everyone: the gateway says so and marks the
    // metrics offline, then reconnects, and the node's new birth clears
    // them.
    broker.cut();
    seen.until("down and offline", |s| {
        s.get("/plant/_quality/Plant/Line1/Setpoint") == Some(&Value::String("offline".into()))
    })
    .await;
    seen.until("back", |s| {
        s.status("state") == Some(Value::String("up".into()))
            && s.get("/plant/_quality/Plant/Line1/Setpoint") == Some(&Value::Null)
            && s.status("nodes") == Some(Value::Int(1))
    })
    .await;

    ticker.abort();
    node.task.abort();
    gateway.stop().await.unwrap();
    broker.stop();
}

/// A node born again in the same session keeps its bdSeq, as the
/// specification says. The birth still brings the metrics it added.
#[tokio::test]
async fn a_node_born_again_in_its_session_brings_its_new_metrics() {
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
    let node = edge(broker.port);
    seen.until("the birth", |s| s.get("/plant/Plant/Line1/Temp").is_some())
        .await;

    node.manager
        .register_metric(SimpleMetricBuilder::new("Added", 7i64))
        .unwrap();
    // Births are timed in milliseconds, and one no later than the last is
    // passed over.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    node.node.rebirth();
    seen.until("the added metric", |s| {
        s.get("/plant/Plant/Line1/Added") == Some(&Value::Int(7))
    })
    .await;
    assert_eq!(seen.status("nodes"), Some(Value::Int(1)));
    // Nothing went offline on the way.
    assert_eq!(seen.get("/plant/_quality/Plant/Line1/Temp"), None);
    assert_eq!(seen.get("/plant/_quality/Plant/Line1/Pump1/Speed"), None);

    node.task.abort();
    gateway.stop().await.unwrap();
    broker.stop();
}
