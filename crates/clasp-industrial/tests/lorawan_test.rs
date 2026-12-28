//! ChirpStack and The Things Stack on the broker in process: an uplink
//! becomes the device's fields and the radio's view, and a downlink write
//! is queued on the device's topic.

#![cfg(feature = "mqtt-profiles")]

mod broker;
mod profiles_support;

use broker::Broker;
use clasp_core::Value;
use profiles_support::{gateway, set, text, Peer, Seen};
use serde_json::{json, Value as Json};
use std::time::Duration;

/// Say `body` on `topic` until `check` holds: the gateway subscribes once
/// the broker has taken it, and an uplink is not kept.
async fn say_until(
    peer: &Peer,
    seen: &mut Seen,
    topic: &str,
    body: &Json,
    check: impl Fn(&Seen) -> bool + Copy,
) {
    for _ in 0..40 {
        peer.say(topic, body, false).await;
        let tries =
            tokio::time::timeout(Duration::from_millis(250), seen.until(topic, check)).await;
        if tries.is_ok() {
            return;
        }
    }
    panic!("the gateway never took {topic}");
}

#[tokio::test]
async fn chirpstack_uplinks_become_points_and_downlinks_go_out() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut chirpstack = Peer::start(
        broker.port,
        "chirpstack",
        &["application/+/device/+/command/down"],
    )
    .await;
    let (gateway, events) = gateway("chirpstack", broker.port, json!({"writes": true})).await;
    let mut seen = Seen::new(events, "/lorawan");
    let up = json!({
        "time": "2026-12-27T09:34:15Z",
        "deviceInfo": {"applicationId": "app-1", "applicationName": "sensors",
            "deviceName": "basement", "devEui": "0101010101010101"},
        "fCnt": 3, "fPort": 2, "data": "qg==",
        "object": {"temperature": 4.5},
        "rxInfo": [{"rssi": -80, "snr": 7.5}]
    });
    say_until(
        &chirpstack,
        &mut seen,
        "application/app-1/device/0101010101010101/event/up",
        &up,
        |s| s.is("/lorawan/sensors/basement/temperature", Value::Float(4.5)),
    )
    .await;
    assert!(seen.is(
        "/lorawan/sensors/basement/lorawan/rssi",
        Value::Float(-80.0)
    ));
    assert!(seen.is(
        "/lorawan/sensors/basement/lorawan/payload",
        Value::Bytes(vec![0xaa])
    ));
    let downlink = seen
        .announced("/lorawan/sensors/basement/lorawan/downlink")
        .expect("announced");
    assert_eq!(downlink.access.as_deref(), Some("w"));
    assert_eq!(
        seen.announced("/lorawan/sensors/basement/lorawan/rssi")
            .unwrap()
            .meta
            .as_ref()
            .unwrap()
            .unit
            .as_deref(),
        Some("dBm")
    );

    gateway
        .send(set(
            "/lorawan/sensors/basement/lorawan/downlink",
            text("01ff"),
        ))
        .await
        .unwrap();
    let down = chirpstack
        .hear("application/app-1/device/0101010101010101/command/down")
        .await;
    assert_eq!(
        down,
        json!({"devEui": "0101010101010101", "confirmed": false, "fPort": 1, "data": "Af8="})
    );
    seen.until("the write counted", |s| {
        s.status("writes") == Some(Value::Int(1))
    })
    .await;
    gateway
        .send(set(
            "/lorawan/sensors/basement/lorawan/downlink",
            text("zz"),
        ))
        .await
        .unwrap();
    seen.until("the refusal", |s| {
        s.status("refused") == Some(Value::Int(1))
    })
    .await;
    assert!(matches!(seen.last_write("why"), Some(Value::String(w)) if w.contains("hex")));
    broker.stop();
}

#[tokio::test]
async fn things_stack_uplinks_become_points() {
    let broker = Broker::start("127.0.0.1:0").await;
    let mut tts = Peer::start(broker.port, "tts", &["v3/app1@ttn/devices/+/down/push"]).await;
    let (gateway, events) = gateway(
        "ttn",
        broker.port,
        json!({"username": "app1@ttn", "password": "not-a-key", "writes": true}),
    )
    .await;
    let mut seen = Seen::new(events, "/ttn");
    let up = json!({
        "end_device_ids": {"device_id": "dev1"},
        "received_at": "2026-12-27T09:34:15Z",
        "uplink_message": {"f_port": 15, "f_cnt": 9, "frm_payload": "AQ==",
            "decoded_payload": {"humidity": 40},
            "rx_metadata": [{"rssi": -35, "snr": 5.25}, {"rssi": -90, "snr": 1}]}
    });
    say_until(&tts, &mut seen, "v3/app1@ttn/devices/dev1/up", &up, |s| {
        s.is("/ttn/dev1/humidity", Value::Int(40))
    })
    .await;
    assert!(seen.is("/ttn/dev1/lorawan/frame", Value::Int(9)));
    assert!(seen.is("/ttn/dev1/lorawan/gateways", Value::Int(2)));
    gateway
        .send(set(
            "/ttn/dev1/lorawan/downlink",
            Value::Bytes(vec![0xbe, 0xef]),
        ))
        .await
        .unwrap();
    let pushed = tts.hear("v3/app1@ttn/devices/dev1/down/push").await;
    assert_eq!(pushed["downlinks"][0]["frm_payload"], json!("vu8="));
    broker.stop();
}
