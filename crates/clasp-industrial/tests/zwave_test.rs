//! A Z-Wave JS UI gateway on the broker in process: the gateway is found by
//! its status, its nodes listed through its API, values follow their
//! topics, a dead node is offline, and writes go through `writeValue`, its
//! answer saying whether they landed.

#![cfg(feature = "mqtt-profiles")]

mod broker;
mod profiles_support;

use broker::Broker;
use clasp_core::Value;
use profiles_support::{gateway, set, text, Peer, Seen};
use serde_json::{json, Value as Json};

const API: &str = "zwave/_CLIENTS/ZWAVE_GATEWAY-home/api";

fn nodes() -> Json {
    let value = |cc: u64, class: &str, property: &str, writeable: bool, value: Json| {
        json!({"id": format!("{cc}-0-{property}"), "commandClass": cc,
               "commandClassName": class, "endpoint": 0, "property": property,
               "propertyName": property, "type": "number", "readable": true,
               "writeable": writeable, "min": 0, "max": 99, "value": value})
    };
    json!([
        {"id": 2, "name": "dimmer", "loc": "kitchen", "status": "Alive", "values": {
            "38-0-currentValue": value(38, "Multilevel Switch", "currentValue", false, json!(40)),
            "38-0-targetValue": value(38, "Multilevel Switch", "targetValue", true, json!(40))}},
        {"id": 3, "name": "", "loc": "", "status": "Dead", "values": {
            "37-0-currentValue": {"id": "37-0-currentValue", "commandClass": 37,
                "commandClassName": "Binary Switch", "endpoint": 0, "property": "currentValue",
                "propertyName": "currentValue", "type": "boolean", "readable": true,
                "writeable": false, "value": false}}}
    ])
}

#[tokio::test]
async fn nodes_are_listed_and_writes_answered() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut zui = Peer::start(
        broker.port,
        "ZWAVE_GATEWAY-home",
        &[&format!("{API}/+/set")],
    )
    .await;
    zui.say(
        "zwave/_CLIENTS/ZWAVE_GATEWAY-home/status",
        &json!({"value": true, "time": 1}),
        true,
    )
    .await;
    let (gateway, events) = gateway("zwave-js-ui", broker.port, json!({"writes": true})).await;
    let mut seen = Seen::new(events, "/zwave");

    // Found by its kept status, then asked.
    assert_eq!(
        zui.hear(&format!("{API}/getNodes/set")).await,
        json!({"args": []})
    );
    let answer = json!({"success": true, "message": "Success zwave api call",
        "result": nodes(), "origin": {"args": []}});
    zui.say(&format!("{API}/getNodes"), &answer, false).await;
    let current = "/zwave/kitchen/dimmer/Multilevel_Switch/currentValue";
    let target = "/zwave/kitchen/dimmer/Multilevel_Switch/targetValue";
    seen.until("the nodes' values", |s| s.is(current, Value::Float(40.0)))
        .await;
    assert_eq!(
        seen.announced(target).unwrap().access.as_deref(),
        Some("rw")
    );
    seen.until("the dead node offline", |s| {
        s.quality("nodeID_3/Binary_Switch/currentValue") == Some(&text("offline"))
    })
    .await;

    zui.say(
        "zwave/kitchen/2/38/0/currentValue",
        &json!({"time": 2, "value": 60}),
        false,
    )
    .await;
    seen.until("a new value", |s| s.is(current, Value::Float(60.0)))
        .await;

    gateway.send(set(target, Value::Int(70))).await.unwrap();
    let call = zui.hear(&format!("{API}/writeValue/set")).await;
    assert_eq!(
        call["args"],
        json!([{"nodeId": 2, "commandClass": 38, "endpoint": 0, "property": "targetValue"}, 70])
    );
    let reply = |status: u64, call: &Json| {
        json!({"success": true, "message": "Success zwave api call",
               "result": {"status": status}, "args": call["args"], "origin": call})
    };
    zui.say(&format!("{API}/writeValue"), &reply(255, &call), false)
        .await;
    zui.say(
        "zwave/kitchen/2/38/0/targetValue",
        &json!({"time": 3, "value": 70}),
        false,
    )
    .await;
    seen.until("the target", |s| s.is(target, Value::Float(70.0)))
        .await;
    assert_eq!(seen.last_write("ok"), Some(Value::Bool(true)));

    // The node refuses: the value goes back.
    gateway.send(set(target, Value::Int(80))).await.unwrap();
    let call = zui.hear(&format!("{API}/writeValue/set")).await;
    seen.values.remove(target);
    zui.say(&format!("{API}/writeValue"), &reply(2, &call), false)
        .await;
    seen.until("the value back", |s| s.is(target, Value::Float(70.0)))
        .await;
    assert_eq!(seen.last_write("why"), Some(text("the node refused it")));

    // The gateway stops: its last will says so.
    zui.say(
        "zwave/_CLIENTS/ZWAVE_GATEWAY-home/status",
        &json!({"value": false}),
        true,
    )
    .await;
    seen.until("the gateway down", |s| {
        s.status("state") == Some(text("down"))
    })
    .await;
    assert_eq!(
        seen.status("error"),
        Some(text("Z-Wave JS UI says it is offline"))
    );
    broker.stop();
}
