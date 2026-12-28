use super::*;
use serde_json::json;

fn profile(options: Json) -> ThingsStack {
    ThingsStack::from_options("ttn", "mqtts://eu1.cloud.thethings.network", &options)
        .unwrap()
        .1
}

/// An uplink as The Things Stack's data formats page shows it.
pub(crate) fn uplink() -> Json {
    json!({
        "end_device_ids": {"device_id": "dev1", "application_ids": {"application_id": "app1"},
            "dev_eui": "0004A30B001C0530", "dev_addr": "00BCB929"},
        "received_at": "2020-02-12T15:15:45.787955315Z",
        "uplink_message": {
            "f_port": 15,
            "frm_payload": "VGVtcGVyYXR1cmUgPSAwLjA=",
            "decoded_payload": {"temperature": 21.5, "humidity": 40},
            "rx_metadata": [{"gateway_ids": {"gateway_id": "gtw1"}, "rssi": -35, "snr": 5.2}],
            "settings": {"data_rate": {"lora": {"bandwidth": 125000, "spreading_factor": 7}}}
        }
    })
}

#[test]
fn uplinks_of_the_users_application_are_read() {
    let mut t = profile(json!({"username": "app1@ttn", "password": "key"}));
    let now = Instant::now();
    assert!(t.at_most_once());
    assert_eq!(
        t.connected(now),
        vec![Happening::Send(Out::Subscribe(vec![
            "v3/app1@ttn/devices/+/up".into()
        ]))]
    );
    let said = t.message(
        "v3/app1@ttn/devices/dev1/up",
        uplink().to_string().as_bytes(),
        now,
    );
    assert!(matches!(&said[0], Happening::Device(d) if d.key == "dev1" && d.name == "dev1"));
    let Happening::Values(device, values) = &said[1] else {
        panic!("{said:?}")
    };
    assert_eq!(device, "dev1");
    let find = |k: &str| {
        values
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(find("temperature"), Some(Ok(Value::Float(21.5))));
    assert_eq!(find("humidity"), Some(Ok(Value::Int(40))));
    assert_eq!(find("lorawan/rssi"), Some(Ok(Value::Float(-35.0))));
    // A counter of 0 is left out of the JSON.
    assert_eq!(find("lorawan/frame"), Some(Ok(Value::Int(0))));
    assert_eq!(find("lorawan/port"), Some(Ok(Value::Int(15))));
    assert_eq!(
        find("lorawan/seen"),
        Some(Ok(Value::String("2020-02-12T15:15:45.787955315Z".into())))
    );
    assert!(t
        .message("v3/other@ttn/devices/dev1/up", b"{}", now)
        .is_empty());
    assert!(t
        .message("v3/app1@ttn/devices/dev1/join", b"{}", now)
        .is_empty());
}

#[test]
fn a_downlink_is_pushed() {
    let mut t = profile(json!({"username": "app1@ttn", "application": "app2@ttn"}));
    let w = t
        .write(
            "dev1",
            "lorawan/downlink",
            &Value::Map(
                [
                    ("port".to_string(), Value::Int(15)),
                    (
                        "object".to_string(),
                        Value::Map([("led".to_string(), Value::Bool(true))].into()),
                    ),
                ]
                .into(),
            ),
        )
        .unwrap();
    let Out::Publish { topic, payload } = &w.out[0] else {
        panic!("{w:?}")
    };
    assert_eq!(topic, "v3/app2@ttn/devices/dev1/down/push");
    let body: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(
        body,
        json!({"downlinks": [{"f_port": 15, "confirmed": false, "priority": "NORMAL",
            "decoded_payload": {"led": true}}]})
    );
    let w = t
        .write("dev1", "lorawan/downlink", &Value::Bytes(vec![0xbe, 0xef]))
        .unwrap();
    let Out::Publish { payload, .. } = &w.out[0] else {
        panic!("{w:?}")
    };
    let body: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(body["downlinks"][0]["frm_payload"], json!("vu8="));
}

#[test]
fn the_application_must_be_known() {
    let err = ThingsStack::from_options("t", "h", &json!(null)).unwrap_err();
    assert!(err.contains("username"), "{err}");
    let (s, _) = ThingsStack::from_options("t", "h", &json!({"username": "a@ttn"})).unwrap();
    assert_eq!(s.namespace, "/ttn");
}
