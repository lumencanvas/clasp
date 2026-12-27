//! The edge node against the host gateway, each on its own side of a
//! broker: what a SCADA system sees of a router's params, and its writes.

#![cfg(feature = "sparkplug")]

mod broker;
mod sparkplug_support;

use broker::Broker;
use clasp_bridge::{Bridge, BridgeSpec};
use clasp_core::Value;
use serde_json::json;
use sparkplug_support::{set, Seen};

fn bridge(protocol: &str, id: &str, port: u16, options: serde_json::Value) -> Box<dyn Bridge> {
    clasp_industrial::create_bridge(BridgeSpec {
        id: id.into(),
        protocol: protocol.into(),
        addr: format!("127.0.0.1:{port}"),
        options: Some(options),
        ..Default::default()
    })
    .unwrap()
}

fn text(s: &str) -> Value {
    Value::String(s.into())
}

#[tokio::test]
async fn params_go_out_as_an_edge_node_and_take_a_hosts_writes() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut host = bridge(
        "sparkplug",
        "scada",
        broker.port,
        json!({"namespace": "/plant", "writes": true}),
    );
    let mut seen = Seen::new(host.start().await.unwrap());
    seen.until("the host up", |s| s.status("state") == Some(text("up")))
        .await;

    let mut edge = bridge(
        "sparkplug-edge",
        "out",
        broker.port,
        json!({"namespace": "/lights", "group": "Show", "node": "Desk", "writes": true}),
    );
    let mut router = Seen::new(edge.start().await.unwrap());
    // What the router holds comes first, and is in the first birth.
    edge.send(set("/lights/master", Value::Float(0.8)))
        .await
        .unwrap();
    edge.send(set("/lights/fixture/1/dimmer", Value::Int(10)))
        .await
        .unwrap();
    edge.send(set("/lights/scene", text("warm"))).await.unwrap();
    edge.send(set(
        "/lights/rgb",
        Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)]),
    ))
    .await
    .unwrap();
    edge.send(set("/lights/_status", text("an old status")))
        .await
        .unwrap();

    let at = |metric: &str| format!("/plant/Show/Desk/{metric}");
    seen.until("the birth", |s| {
        s.get(&at("fixture/1/dimmer")) == Some(&Value::Int(10))
    })
    .await;
    assert_eq!(seen.get(&at("master")), Some(&Value::Float(0.8)));
    assert_eq!(seen.get(&at("scene")), Some(&text("warm")));
    assert_eq!(
        seen.get(&at("rgb")),
        Some(&Value::Array(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Int(3)
        ]))
    );
    assert!(
        seen.get(&at("_status")).is_none(),
        "its own status stays home"
    );
    assert_eq!(seen.status("nodes"), Some(Value::Int(1)));
    // One birth for all of them: it waited for them to settle.
    router
        .until("one birth", |s| {
            s.status_at("/lights/_sparkplug-edge/out", "births") == Some(Value::Int(1))
        })
        .await;
    assert_eq!(
        router.status_at("/lights/_sparkplug-edge/out", "state"),
        Some(text("up"))
    );
    // Its status is its own, never in place of a gateway's in the namespace.
    assert_eq!(router.get("/lights/_status"), None);

    // A change goes out as DATA.
    edge.send(set("/lights/fixture/1/dimmer", Value::Int(200)))
        .await
        .unwrap();
    seen.until("data", |s| {
        s.get(&at("fixture/1/dimmer")) == Some(&Value::Int(200))
    })
    .await;

    // A fraction makes the metric a Double, and a new param is born too.
    edge.send(set("/lights/fixture/1/dimmer", Value::Float(127.5)))
        .await
        .unwrap();
    edge.send(set("/lights/fixture/2/dimmer", Value::Int(5)))
        .await
        .unwrap();
    seen.until("the rebirth", |s| {
        s.get(&at("fixture/1/dimmer")) == Some(&Value::Float(127.5))
            && s.get(&at("fixture/2/dimmer")) == Some(&Value::Int(5))
    })
    .await;

    // A host writes a metric: the router gets it, and the host hears the
    // new value back as DATA.
    host.send(set(&at("scene"), text("cool"))).await.unwrap();
    router
        .until("the write on the router", |s| {
            s.get("/lights/scene") == Some(&text("cool"))
        })
        .await;
    seen.until("the new value back", |s| {
        s.get(&at("scene")) == Some(&text("cool"))
    })
    .await;
    router
        .until("the write counted", |s| {
            s.status_at("/lights/_sparkplug-edge/out", "writes") == Some(Value::Int(1))
        })
        .await;

    // Stopping the edge node sends its death.
    edge.stop().await.unwrap();
    seen.until("the death", |s| {
        s.get("/plant/_quality/Show/Desk/scene") == Some(&text("offline"))
    })
    .await;
    host.stop().await.unwrap();
    broker.stop();
}

#[tokio::test]
async fn without_writes_the_metrics_are_read_only() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut host = bridge(
        "sparkplug",
        "scada",
        broker.port,
        json!({"namespace": "/plant", "writes": true}),
    );
    let mut seen = Seen::new(host.start().await.unwrap());
    let mut edge = bridge(
        "sparkplug-edge",
        "out",
        broker.port,
        json!({"namespace": "/lights", "node": "Desk"}),
    );
    let _router = edge.start().await.unwrap();
    edge.send(set("/lights/master", Value::Int(1)))
        .await
        .unwrap();
    seen.until("the birth", |s| {
        s.get("/plant/CLASP/Desk/master") == Some(&Value::Int(1))
    })
    .await;

    host.send(set("/plant/CLASP/Desk/master", Value::Int(0)))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("refused") == Some(Value::Int(1))
    })
    .await;
    let Some(Value::Map(last)) = seen.status("last_write") else {
        panic!("no last write");
    };
    assert!(
        matches!(&last["why"], Value::String(why) if why.contains("read only")),
        "{last:?}"
    );
    assert_eq!(
        seen.get("/plant/CLASP/Desk/master"),
        Some(&Value::Int(1)),
        "put back"
    );
    edge.stop().await.unwrap();
    host.stop().await.unwrap();
    broker.stop();
}
