use super::*;
use serde_json::json;

fn profile(options: Json) -> ChirpStack {
    ChirpStack::from_options("lora", "127.0.0.1", &options)
        .unwrap()
        .1
}

/// An `up` event as ChirpStack v4's docs show it, with a codec's object.
pub(crate) fn up() -> Json {
    json!({
        "deduplicationId": "3ac7e3c4-4401-4b8d-9386-a5c902f9202d",
        "time": "2022-07-18T09:34:15.775023242+00:00",
        "deviceInfo": {"tenantId": "52f14cd4", "tenantName": "ChirpStack",
            "applicationId": "17c82e96-be03-4f38-aef3-f83d48582d97", "applicationName": "sensors",
            "deviceProfileName": "E103", "deviceName": "basement", "devEui": "0101010101010101"},
        "devAddr": "00189440", "dr": 1, "fCnt": 12, "fPort": 2,
        "data": "qg==",
        "object": {"temperature": 4.5, "door": {"open": false}},
        "rxInfo": [
            {"gatewayId": "0016c001f153a14c", "rssi": -96, "snr": 4.5},
            {"gatewayId": "0016c001f153a14d", "rssi": -61, "snr": 9.25}
        ]
    })
}

const TOPIC: &str =
    "application/17c82e96-be03-4f38-aef3-f83d48582d97/device/0101010101010101/event/up";

fn values(said: &[Happening]) -> Vec<(String, Result<Value, String>)> {
    let mut values = said
        .iter()
        .find_map(|h| match h {
            Happening::Values(_, v) => Some(v.clone()),
            _ => None,
        })
        .expect("values");
    values.sort_by(|a, b| a.0.cmp(&b.0));
    values
}

#[test]
fn an_uplink_gives_its_fields_and_the_radio() {
    let mut c = profile(json!(null));
    let now = Instant::now();
    assert_eq!(
        c.connected(now),
        vec![Happening::Send(Out::Subscribe(vec![
            "application/+/device/+/event/+".into()
        ]))]
    );
    let said = c.message(TOPIC, up().to_string().as_bytes(), now);
    let Happening::Device(device) = &said[0] else {
        panic!("{said:?}")
    };
    assert_eq!(
        (device.key.as_str(), device.name.as_str()),
        ("0101010101010101", "sensors/basement")
    );
    assert!(device
        .points
        .iter()
        .any(|p| p.key == "lorawan/battery" && p.unit.as_deref() == Some("%")));
    let got = values(&said);
    let find = |k: &str| got.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    assert_eq!(find("temperature"), Some(Ok(Value::Float(4.5))));
    assert_eq!(find("door/open"), Some(Ok(Value::Bool(false))));
    assert_eq!(
        find("lorawan/rssi"),
        Some(Ok(Value::Float(-61.0))),
        "the best gateway"
    );
    assert_eq!(find("lorawan/snr"), Some(Ok(Value::Float(9.25))));
    assert_eq!(find("lorawan/gateways"), Some(Ok(Value::Int(2))));
    assert_eq!(find("lorawan/frame"), Some(Ok(Value::Int(12))));
    assert_eq!(find("lorawan/payload"), Some(Ok(Value::Bytes(vec![0xaa]))));
    // Described once; a rename describes it again.
    assert!(!matches!(
        c.message(TOPIC, up().to_string().as_bytes(), now)[0],
        Happening::Device(_)
    ));
    let mut renamed = up();
    renamed["deviceInfo"]["deviceName"] = json!("cellar");
    let said = c.message(TOPIC, renamed.to_string().as_bytes(), now);
    assert!(matches!(&said[0], Happening::Device(d) if d.name == "sensors/cellar"));
}

#[test]
fn a_status_event_gives_the_battery_unless_on_mains() {
    let mut c = profile(json!(null));
    let now = Instant::now();
    let topic = TOPIC.replace("/up", "/status");
    let status = json!({"deviceInfo": up()["deviceInfo"], "margin": 7, "batteryLevel": 88.5});
    let got = values(&c.message(&topic, status.to_string().as_bytes(), now));
    assert_eq!(got[0], ("lorawan/battery".into(), Ok(Value::Float(88.5))));
    assert_eq!(got[1], ("lorawan/margin".into(), Ok(Value::Int(7))));
    let mains =
        json!({"deviceInfo": up()["deviceInfo"], "externalPowerSource": true, "batteryLevel": 0});
    let got = values(&c.message(&topic, mains.to_string().as_bytes(), now));
    assert_eq!(got.len(), 1);
    assert!(c
        .message(&TOPIC.replace("/up", "/log"), b"{}", now)
        .is_empty());
}

#[test]
fn protobuf_events_are_said_once() {
    let mut c = profile(json!(null));
    let now = Instant::now();
    let said = c.message(TOPIC, &[0x0a, 0x24, 0x33], now);
    assert!(matches!(&said[0], Happening::Hint(Some(h)) if h.contains("json = true")));
    assert!(c.message(TOPIC, &[0x0a], now).is_empty());
    let said = c.message(TOPIC, up().to_string().as_bytes(), now);
    assert_eq!(said[0], Happening::Hint(None));
}

#[test]
fn a_downlink_is_queued_on_the_devices_command_topic() {
    let mut c = profile(json!({"application": "17c82e96-be03-4f38-aef3-f83d48582d97"}));
    let now = Instant::now();
    assert!(c
        .write(
            "0101010101010101",
            "lorawan/downlink",
            &Value::Bytes(vec![1])
        )
        .is_err());
    c.message(TOPIC, up().to_string().as_bytes(), now);
    let w = c
        .write(
            "0101010101010101",
            "lorawan/downlink",
            &Value::String("01ff".into()),
        )
        .unwrap();
    let Out::Publish { topic, payload } = &w.out[0] else {
        panic!("{w:?}")
    };
    assert_eq!(
        topic,
        "application/17c82e96-be03-4f38-aef3-f83d48582d97/device/0101010101010101/command/down"
    );
    let body: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(
        body,
        json!({"devEui": "0101010101010101", "confirmed": false, "fPort": 1, "data": "Af8="})
    );
    assert_eq!(w.confirm, Confirm::Queued);
    assert!(c
        .write("0101010101010101", "temperature", &Value::Int(1))
        .is_err());
    assert_eq!(
        c.connected(now),
        vec![Happening::Send(Out::Subscribe(vec![
            "application/17c82e96-be03-4f38-aef3-f83d48582d97/device/+/event/+".into()
        ]))]
    );
}

#[test]
fn stale_minutes_are_checked() {
    let (s, _) = ChirpStack::from_options("l", "h", &json!({"stale_minutes": 90})).unwrap();
    assert_eq!(s.stale_after, Some(std::time::Duration::from_secs(5400)));
    assert!(ChirpStack::from_options("l", "h", &json!({"stale_minutes": 0})).is_err());
    assert_eq!(s.namespace, "/lorawan");
}
