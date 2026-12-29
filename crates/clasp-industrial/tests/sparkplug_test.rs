//! A Sparkplug edge node (srad's) and the gateway on a broker in process:
//! births become params, data updates them, writes become commands the
//! node answers, a refused write puts the value back, and a node's death
//! marks its metrics offline until it is born again.

#![cfg(feature = "sparkplug")]

mod broker;
mod sparkplug_support;

use broker::Broker;
use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use serde_json::json;
use sparkplug_support::{edge, set, Seen};

#[tokio::test]
async fn edge_nodes_become_params_and_take_writes() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut gateway = clasp_industrial::create_bridge(BridgeSpec {
        id: "plant".into(),
        protocol: "sparkplug".into(),
        addr: format!("127.0.0.1:{}", broker.port),
        options: Some(json!({"namespace": "/plant", "group": "Plant", "writes": true})),
        ..Default::default()
    })
    .unwrap();
    let mut seen = Seen::new(gateway.start().await.unwrap());
    seen.until("the gateway up", |s| {
        s.status("state") == Some(Value::String("up".into()))
    })
    .await;

    let first = edge(broker.port);
    seen.until("the births", |s| {
        s.get("/plant/Plant/Line1/Temp").is_some()
            && s.get("/plant/Plant/Line1/Pump1/Speed").is_some()
    })
    .await;
    assert_eq!(
        seen.get("/plant/Plant/Line1/Temp"),
        Some(&Value::Float(21.5))
    );
    assert_eq!(
        seen.get("/plant/Plant/Line1/Setpoint"),
        Some(&Value::Int(500))
    );
    assert_eq!(
        seen.get("/plant/Plant/Line1/Pump1/Speed"),
        Some(&Value::Float(1450.5))
    );
    seen.until("the announce", |s| s.announced.len() >= 3).await;
    assert!(seen
        .announced
        .contains(&"/plant/Plant/Line1/Pump1/Speed".to_string()));
    assert!(!seen.announced.iter().any(|a| a.contains("bdSeq")));
    seen.until("a node and a device online", |s| {
        s.status("nodes") == Some(Value::Int(1)) && s.status("devices") == Some(Value::Int(1))
    })
    .await;

    // Data.
    first
        .manager
        .publish_metric(first.temp.update(|t| *t = 22.25))
        .await
        .unwrap();
    seen.until("new data", |s| {
        s.get("/plant/Plant/Line1/Temp") == Some(&Value::Float(22.25))
    })
    .await;

    // A write the node takes and answers.
    gateway
        .send(set("/plant/Plant/Line1/Setpoint", Value::Int(650)))
        .await
        .unwrap();
    seen.until("the node to answer the write", |s| {
        s.get("/plant/Plant/Line1/Setpoint") == Some(&Value::Int(650))
            && s.status("writes") == Some(Value::Int(1))
    })
    .await;

    // A write that does not fit is refused and the value put back.
    seen.values.remove("/plant/Plant/Line1/Setpoint");
    gateway
        .send(set(
            "/plant/Plant/Line1/Setpoint",
            Value::String("high".into()),
        ))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("refused") == Some(Value::Int(1))
            && s.get("/plant/Plant/Line1/Setpoint") == Some(&Value::Int(650))
    })
    .await;

    // The node goes without a word: the broker sends its will.
    first.task.abort();
    drop(first.node);
    seen.until("the death", |s| {
        s.get("/plant/_quality/Plant/Line1/Temp") == Some(&Value::String("offline".into()))
            && s.get("/plant/_quality/Plant/Line1/Pump1/Speed")
                == Some(&Value::String("offline".into()))
            && s.status("nodes") == Some(Value::Int(0))
    })
    .await;

    // Writes to an offline node are refused.
    gateway
        .send(set("/plant/Plant/Line1/Setpoint", Value::Int(700)))
        .await
        .unwrap();
    seen.until("the offline refusal", |s| {
        s.status("refused") == Some(Value::Int(2))
    })
    .await;

    // Born again.
    let second = edge(broker.port);
    seen.until("the rebirth", |s| {
        s.get("/plant/_quality/Plant/Line1/Temp") == Some(&Value::Null)
            && s.status("nodes") == Some(Value::Int(1))
    })
    .await;
    assert_eq!(
        seen.get("/plant/Plant/Line1/Temp"),
        Some(&Value::Float(21.5))
    );

    second.node.cancel().await;
    second.task.abort();
    gateway.stop().await.unwrap();
    seen.until("stopped", |s| {
        s.status("state") == Some(Value::String("stopped".into()))
    })
    .await;
    broker.stop();
}
