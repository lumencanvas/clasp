//! A Zigbee2MQTT on the broker in process, and the gateway: the device
//! list becomes announced points, states become values, a press an event,
//! writes go to `/set` in the device's terms, a device that is offline or
//! removed is marked, and a silent mains device is asked for its state.

#![cfg(feature = "mqtt-profiles")]

mod broker;
mod profiles_support;

use broker::Broker;
use clasp_core::Value;
use profiles_support::{gateway, set, text, Peer, Seen};
use serde_json::{json, Value as Json};
use std::time::Duration;

fn devices() -> Json {
    json!([
        {"ieee_address": "0x00", "type": "Coordinator", "friendly_name": "Coordinator",
         "definition": null},
        {"ieee_address": "0x01", "type": "Router", "friendly_name": "kitchen/bulb",
         "power_source": "Mains (single phase)",
         "definition": {"exposes": [
            {"type": "light", "features": [
                {"type": "binary", "name": "state", "property": "state", "access": 7,
                 "value_on": "ON", "value_off": "OFF"},
                {"type": "numeric", "name": "brightness", "property": "brightness", "access": 7,
                 "value_min": 0, "value_max": 254}]},
            {"type": "numeric", "name": "linkquality", "property": "linkquality", "access": 1,
             "unit": "lqi"}]}},
        {"ieee_address": "0x02", "type": "EndDevice", "friendly_name": "button",
         "power_source": "Battery",
         "definition": {"exposes": [
            {"type": "enum", "name": "action", "property": "action", "access": 1,
             "values": ["single", "double"]},
            {"type": "numeric", "name": "battery", "property": "battery", "access": 1,
             "unit": "%"}]}},
        {"ieee_address": "0x03", "type": "Router", "friendly_name": "lamp",
         "power_source": "Mains (single phase)",
         "definition": {"exposes": [
            {"type": "switch", "features": [
                {"type": "binary", "name": "state", "property": "state", "access": 7,
                 "value_on": "ON", "value_off": "OFF"}]}]}}
    ])
}

async fn zigbee2mqtt(port: u16) -> Peer {
    let peer = Peer::start(
        port,
        "z2m",
        &[
            "zigbee2mqtt/+/set",
            "zigbee2mqtt/+/+/set",
            "zigbee2mqtt/+/get",
        ],
    )
    .await;
    peer.say(
        "zigbee2mqtt/bridge/state",
        &json!({"state": "online"}),
        true,
    )
    .await;
    peer.say("zigbee2mqtt/bridge/devices", &devices(), true)
        .await;
    // The bulb's state kept on the broker, as `retain: true` does.
    peer.say(
        "zigbee2mqtt/kitchen/bulb",
        &json!({"state": "ON", "brightness": 200}),
        true,
    )
    .await;
    peer
}

#[tokio::test]
async fn devices_become_points_and_take_writes() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut z2m = zigbee2mqtt(broker.port).await;
    let (gateway, events) = gateway("zigbee2mqtt", broker.port, json!({"writes": true})).await;
    let mut seen = Seen::new(events, "/zigbee");

    seen.until("the bulb's kept state", |s| {
        s.is("/zigbee/kitchen/bulb/state", Value::Bool(true))
            && s.is("/zigbee/kitchen/bulb/brightness", Value::Float(200.0))
    })
    .await;
    let brightness = seen
        .announced("/zigbee/kitchen/bulb/brightness")
        .expect("announced");
    assert_eq!(brightness.access.as_deref(), Some("rw"));
    assert_eq!(brightness.meta.as_ref().unwrap().range, Some((0.0, 254.0)));
    let action = seen.announced("/zigbee/button/action").expect("announced");
    assert_eq!(action.signal_type, clasp_core::SignalType::Event);
    assert!(seen.announced("/zigbee/Coordinator/linkquality").is_none());
    assert_eq!(seen.status("state"), Some(text("up")));

    // The lamp says nothing: it is asked.
    assert_eq!(z2m.hear("zigbee2mqtt/lamp/get").await, json!({"state": ""}));
    z2m.say("zigbee2mqtt/lamp", &json!({"state": "OFF"}), false)
        .await;
    seen.until("the lamp's state", |s| {
        s.is("/zigbee/lamp/state", Value::Bool(false))
    })
    .await;

    // A press is an event; the battery a value.
    z2m.say(
        "zigbee2mqtt/button",
        &json!({"action": "single", "battery": 80}),
        false,
    )
    .await;
    seen.until("the press", |s| !s.fired.is_empty()).await;
    assert_eq!(
        seen.fired,
        vec![("/zigbee/button/action".into(), text("single"))]
    );
    seen.until("the battery", |s| {
        s.is("/zigbee/button/battery", Value::Float(80.0))
    })
    .await;

    // A write goes out as the device takes it, and its new state confirms it.
    gateway
        .send(set("/zigbee/kitchen/bulb/state", Value::Bool(false)))
        .await
        .unwrap();
    assert_eq!(
        z2m.hear("zigbee2mqtt/kitchen/bulb/set").await,
        json!({"state": "OFF"})
    );
    z2m.say(
        "zigbee2mqtt/kitchen/bulb",
        &json!({"state": "OFF", "brightness": 200}),
        false,
    )
    .await;
    seen.until("the bulb off", |s| {
        s.is("/zigbee/kitchen/bulb/state", Value::Bool(false))
    })
    .await;
    assert_eq!(seen.last_write("ok"), Some(Value::Bool(true)));

    // Out of range: refused, and the value put back.
    seen.values.remove("/zigbee/kitchen/bulb/brightness");
    gateway
        .send(set("/zigbee/kitchen/bulb/brightness", Value::Int(300)))
        .await
        .unwrap();
    seen.until("the value back", |s| {
        s.is("/zigbee/kitchen/bulb/brightness", Value::Float(200.0))
    })
    .await;
    assert_eq!(seen.status("refused"), Some(Value::Int(1)));

    // An offline device takes no writes and its points say so.
    z2m.say(
        "zigbee2mqtt/kitchen/bulb/availability",
        &json!({"state": "offline"}),
        true,
    )
    .await;
    seen.until("the bulb offline", |s| {
        s.quality("kitchen/bulb/state") == Some(&text("offline"))
    })
    .await;
    gateway
        .send(set("/zigbee/kitchen/bulb/state", Value::Bool(true)))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("refused") == Some(Value::Int(2))
    })
    .await;
    assert_eq!(seen.last_write("why"), Some(text("the device is offline")));
    assert!(
        z2m.quiet("zigbee2mqtt/kitchen/bulb/set", Duration::from_millis(300))
            .await
    );
    z2m.say(
        "zigbee2mqtt/kitchen/bulb/availability",
        &json!({"state": "online"}),
        true,
    )
    .await;
    seen.until("the bulb back", |s| {
        s.quality("kitchen/bulb/state").is_none()
    })
    .await;

    // Zigbee2MQTT stops: everything is offline and the status down.
    z2m.say(
        "zigbee2mqtt/bridge/state",
        &json!({"state": "offline"}),
        true,
    )
    .await;
    seen.until("the bridge down", |s| {
        s.status("state") == Some(text("down"))
    })
    .await;
    assert_eq!(
        seen.status("error"),
        Some(text("Zigbee2MQTT says it is offline"))
    );
    seen.until("every point offline", |s| {
        s.quality("lamp/state") == Some(&text("offline"))
    })
    .await;
    z2m.say(
        "zigbee2mqtt/bridge/state",
        &json!({"state": "online"}),
        true,
    )
    .await;
    seen.until("the bridge up", |s| s.status("state") == Some(text("up")))
        .await;

    // A device taken out of the network is marked removed.
    let mut fewer = devices();
    fewer
        .as_array_mut()
        .unwrap()
        .retain(|d| d["friendly_name"] != "lamp");
    z2m.say("zigbee2mqtt/bridge/devices", &fewer, true).await;
    seen.until("the lamp removed", |s| {
        s.quality("lamp/state") == Some(&text("removed"))
    })
    .await;
    assert!(seen.announced("/zigbee/lamp/state").is_none());
    broker.stop();
}

#[tokio::test]
async fn a_write_the_device_never_answers_is_put_back() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut z2m = zigbee2mqtt(broker.port).await;
    let (gateway, events) = gateway(
        "zigbee2mqtt",
        broker.port,
        json!({"writes": true, "read_on_start": false, "namespace": "/z"}),
    )
    .await;
    let mut seen = Seen::new(events, "/z");
    seen.until("the bulb", |s| {
        s.is("/z/kitchen/bulb/brightness", Value::Float(200.0))
    })
    .await;
    gateway
        .send(set("/z/kitchen/bulb/brightness", Value::Int(10)))
        .await
        .unwrap();
    assert_eq!(
        z2m.hear("zigbee2mqtt/kitchen/bulb/set").await,
        json!({"brightness": 10})
    );
    seen.values.remove("/z/kitchen/bulb/brightness");
    seen.until("the value back", |s| {
        s.is("/z/kitchen/bulb/brightness", Value::Float(200.0))
    })
    .await;
    assert_eq!(seen.last_write("ok"), Some(Value::Bool(false)));
    assert_eq!(
        seen.last_write("why"),
        Some(text("the device sent no new value within 10 seconds"))
    );
    broker.stop();
}

#[tokio::test]
async fn writes_are_off_unless_turned_on() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut z2m = zigbee2mqtt(broker.port).await;
    let (gateway, events) =
        gateway("zigbee2mqtt", broker.port, json!({"read_on_start": false})).await;
    let mut seen = Seen::new(events, "/zigbee");
    seen.until("the bulb", |s| {
        s.get("/zigbee/kitchen/bulb/state").is_some()
    })
    .await;
    assert_eq!(
        seen.announced("/zigbee/kitchen/bulb/state")
            .unwrap()
            .access
            .as_deref(),
        Some("r")
    );
    gateway
        .send(set("/zigbee/kitchen/bulb/state", Value::Bool(false)))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("refused") == Some(Value::Int(1))
    })
    .await;
    assert_eq!(
        seen.last_write("why"),
        Some(text("writes are off for this gateway"))
    );
    assert!(
        z2m.quiet("zigbee2mqtt/kitchen/bulb/set", Duration::from_millis(300))
            .await
    );
    broker.stop();
}
