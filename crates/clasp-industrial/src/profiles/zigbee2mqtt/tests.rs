use super::*;
use serde_json::json;

fn profile(options: Json) -> Zigbee2Mqtt {
    Zigbee2Mqtt::from_options("z", "127.0.0.1", &options)
        .unwrap()
        .1
}

/// A bulb, a button, a sensor on battery, the coordinator, and one
/// disabled device, as `bridge/devices` lists them.
pub(crate) fn devices() -> Json {
    json!([
        {"ieee_address": "0x00", "type": "Coordinator", "friendly_name": "Coordinator",
         "supported": false, "definition": null, "power_source": null},
        {"ieee_address": "0x01", "type": "Router", "friendly_name": "kitchen/bulb",
         "power_source": "Mains (single phase)",
         "definition": {"model": "LED1545G12", "exposes": [
            {"type": "light", "features": [
                {"type": "binary", "name": "state", "property": "state", "access": 7,
                 "value_on": "ON", "value_off": "OFF", "value_toggle": "TOGGLE"},
                {"type": "numeric", "name": "brightness", "property": "brightness", "access": 7,
                 "value_min": 0, "value_max": 254},
                {"type": "numeric", "name": "color_temp", "property": "color_temp", "access": 7,
                 "unit": "mired", "value_min": 250, "value_max": 454,
                 "presets": [{"name": "coolest", "value": 250}]},
                {"type": "composite", "name": "color_xy", "property": "color", "access": 2,
                 "features": [
                    {"type": "numeric", "name": "x", "property": "x", "access": 7},
                    {"type": "numeric", "name": "y", "property": "y", "access": 7}]}
            ]},
            {"type": "enum", "name": "effect", "property": "effect", "access": 2,
             "values": ["blink", "breathe"]},
            {"type": "numeric", "name": "linkquality", "property": "linkquality", "access": 1,
             "unit": "lqi", "value_min": 0, "value_max": 255}
         ]}},
        {"ieee_address": "0x02", "type": "EndDevice", "friendly_name": "button",
         "power_source": "Battery",
         "definition": {"exposes": [
            {"type": "enum", "name": "action", "property": "action", "access": 1,
             "values": ["single", "double"]},
            {"type": "numeric", "name": "battery", "property": "battery", "access": 1,
             "unit": "%", "value_min": 0, "value_max": 100}
         ]}},
        {"ieee_address": "0x03", "type": "Router", "friendly_name": "plug",
         "power_source": "Mains (single phase)", "disabled": true,
         "definition": {"exposes": []}},
        {"ieee_address": "0x04", "type": "Router", "friendly_name": "lamp",
         "power_source": "Mains (single phase)",
         "definition": {"exposes": [
            {"type": "switch", "features": [
                {"type": "binary", "name": "state", "property": "state", "access": 7,
                 "value_on": "ON", "value_off": "OFF"}]}
         ]}}
    ])
}

fn listed(z: &mut Zigbee2Mqtt, now: Instant) -> Vec<Happening> {
    z.connected(now);
    let payload = devices().to_string();
    z.message("zigbee2mqtt/bridge/devices", payload.as_bytes(), now)
}

fn spec_of<'a>(said: &'a [Happening], device: &str) -> &'a DeviceSpec {
    said.iter()
        .find_map(|h| match h {
            Happening::Devices(list) => list.iter().find(|d| d.key == device),
            _ => None,
        })
        .expect("the device is listed")
}

fn point<'a>(device: &'a DeviceSpec, key: &str) -> &'a Spec {
    device
        .points
        .iter()
        .find(|p| p.key == key)
        .expect("the point is described")
}

#[test]
fn the_lists_are_read_before_any_state() {
    let mut z = profile(json!(null));
    let now = Instant::now();
    assert_eq!(
        z.connected(now),
        vec![Happening::Send(Out::Subscribe(vec![
            "zigbee2mqtt/bridge/state".into(),
            "zigbee2mqtt/bridge/devices".into(),
            "zigbee2mqtt/bridge/groups".into(),
        ]))]
    );
    // A state before the list is no device's.
    assert!(z
        .message("zigbee2mqtt/kitchen/bulb", br#"{"state":"ON"}"#, now)
        .is_empty());
    let said = listed(&mut z, now);
    assert_eq!(
        said[0],
        Happening::Send(Out::Subscribe(vec!["zigbee2mqtt/#".into()]))
    );
    assert_eq!(said[1], Happening::Hint(None));
    let Happening::Devices(list) = &said[2] else {
        panic!("{said:?}")
    };
    let keys: Vec<&str> = list.iter().map(|d| d.key.as_str()).collect();
    assert_eq!(
        keys,
        ["0x01", "0x02", "0x04"],
        "no coordinator, nothing disabled"
    );
}

#[test]
fn exposes_give_types_units_ranges_and_access() {
    let mut z = profile(json!(null));
    let said = listed(&mut z, Instant::now());
    let bulb = spec_of(&said, "0x01");
    assert_eq!(bulb.name, "kitchen/bulb");
    let state = point(bulb, "state");
    assert_eq!(
        (state.datatype, state.readable, state.writable),
        ("bool", true, true)
    );
    let brightness = point(bulb, "brightness");
    assert_eq!(
        (brightness.datatype, brightness.range),
        ("f64", Some((0.0, 254.0)))
    );
    assert_eq!(point(bulb, "color_temp").unit.as_deref(), Some("mired"));
    let color = point(bulb, "color");
    assert_eq!(
        (color.datatype, color.readable, color.writable),
        ("map", true, true)
    );
    let effect = point(bulb, "effect");
    assert_eq!((effect.readable, effect.writable), (false, true));
    assert_eq!(effect.description.as_deref(), Some("blink, breathe"));
    let button = spec_of(&said, "0x02");
    let action = point(button, "action");
    assert!(action.event && !action.writable);
}

#[test]
fn a_state_becomes_values_and_a_press_an_event() {
    let mut z = profile(json!(null));
    let now = Instant::now();
    listed(&mut z, now);
    let said = z.message(
        "zigbee2mqtt/kitchen/bulb",
        br#"{"state":"ON","brightness":200,"color":{"x":0.3,"y":0.4},"update":{"state":"idle"}}"#,
        now,
    );
    let Happening::Values(device, mut values) = said[0].clone() else {
        panic!("{said:?}")
    };
    values.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(device, "0x01");
    assert_eq!(values[0].0, "brightness");
    assert_eq!(values[0].1, Ok(Value::Float(200.0)));
    assert!(matches!(&values[1], (k, Ok(Value::Map(m))) if k == "color" && m.len() == 2));
    assert_eq!(values[2], ("state".into(), Ok(Value::Bool(true))));
    // Not exposed: learned as it comes.
    assert!(matches!(&values[3], (k, Ok(Value::Map(_))) if k == "update"));
    let said = z.message(
        "zigbee2mqtt/button",
        br#"{"action":"double","battery":90}"#,
        now,
    );
    assert_eq!(
        said[1],
        Happening::Event(
            "0x02".into(),
            "action".into(),
            Value::String("double".into())
        )
    );
    // An emptied action is no press.
    let said = z.message("zigbee2mqtt/button", br#"{"action":"","battery":90}"#, now);
    assert_eq!(said.len(), 1);
    let said = z.message("zigbee2mqtt/kitchen/bulb", br#"{"state":"MAYBE"}"#, now);
    assert!(matches!(&said[0], Happening::Values(_, v) if v[0].1.is_err()));
}

#[test]
fn availability_and_the_bridge_say_who_is_online() {
    let mut z = profile(json!(null));
    let now = Instant::now();
    listed(&mut z, now);
    assert_eq!(
        z.message(
            "zigbee2mqtt/kitchen/bulb/availability",
            br#"{"state":"offline"}"#,
            now
        ),
        vec![Happening::Online("0x01".into(), false)]
    );
    // Before 1.30 availability was plain text.
    assert_eq!(
        z.message("zigbee2mqtt/lamp/availability", b"online", now),
        vec![Happening::Online("0x04".into(), true)]
    );
    assert_eq!(
        z.message("zigbee2mqtt/bridge/state", br#"{"state":"offline"}"#, now),
        vec![Happening::Source(false)]
    );
    assert_eq!(
        z.message("zigbee2mqtt/bridge/state", b"online", now),
        vec![Happening::Source(true)]
    );
    // Commands, ours too, are not states.
    assert!(z
        .message("zigbee2mqtt/kitchen/bulb/set", br#"{"state":"ON"}"#, now)
        .is_empty());
    assert!(z
        .message("zigbee2mqtt/bridge/logging", br#"{"level":"info"}"#, now)
        .is_empty());
}

fn body(write: &Write) -> (String, Json) {
    let Out::Publish { topic, payload } = &write.out[0] else {
        panic!("{write:?}")
    };
    (topic.clone(), serde_json::from_slice(payload).unwrap())
}

#[test]
fn writes_go_to_set_in_the_devices_own_terms() {
    let mut z = profile(json!(null));
    listed(&mut z, Instant::now());
    let w = z.write("0x01", "state", &Value::Bool(true)).unwrap();
    assert_eq!(
        body(&w),
        (
            "zigbee2mqtt/kitchen/bulb/set".into(),
            json!({"state": "ON"})
        )
    );
    assert_eq!(w.confirm, Confirm::Value);
    let w = z
        .write("0x01", "state", &Value::String("toggle".into()))
        .unwrap();
    assert_eq!(body(&w).1, json!({"state": "TOGGLE"}));
    let w = z.write("0x01", "brightness", &Value::Float(127.0)).unwrap();
    assert_eq!(body(&w).1, json!({"brightness": 127}));
    assert!(z
        .write("0x01", "brightness", &Value::Int(300))
        .unwrap_err()
        .contains("above"));
    let w = z
        .write("0x01", "color_temp", &Value::String("coolest".into()))
        .unwrap();
    assert_eq!(body(&w).1, json!({"color_temp": "coolest"}));
    let w = z
        .write("0x01", "effect", &Value::String("blink".into()))
        .unwrap();
    assert_eq!(
        w.confirm,
        Confirm::Queued,
        "a property only set is never reported"
    );
    assert!(z
        .write("0x01", "effect", &Value::String("dance".into()))
        .is_err());
    assert!(z.write("0x01", "brightness", &Value::Bool(true)).is_err());
    assert!(z.write("0x09", "state", &Value::Bool(true)).is_err());
}

#[test]
fn a_group_offers_what_all_its_members_take() {
    let mut z = profile(json!(null));
    let now = Instant::now();
    listed(&mut z, now);
    let groups = json!([
        {"id": 3, "friendly_name": "lights", "members": [
            {"ieee_address": "0x01", "endpoint": 1}, {"ieee_address": "0x04", "endpoint": 1}]}
    ]);
    let said = z.message(
        "zigbee2mqtt/bridge/groups",
        groups.to_string().as_bytes(),
        now,
    );
    let group = spec_of(&said, "group:3");
    let keys: Vec<&str> = group.points.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(
        keys,
        ["state"],
        "only the state is common to the bulb and the lamp"
    );
    let w = z.write("group:3", "state", &Value::Bool(false)).unwrap();
    assert_eq!(
        body(&w),
        ("zigbee2mqtt/lights/set".into(), json!({"state": "OFF"}))
    );
}

#[test]
fn mains_devices_not_heard_from_are_asked_a_few_a_second() {
    let mut z = profile(json!(null));
    let start = Instant::now();
    listed(&mut z, start);
    assert!(
        z.tick(start + Duration::from_secs(1)).is_empty(),
        "retained states first"
    );
    // The lamp spoke for itself; the battery button is never asked.
    z.message("zigbee2mqtt/lamp", br#"{"state":"OFF"}"#, start);
    let at = start + SETTLE;
    let said = z.tick(at);
    let [Happening::Send(Out::Publish { topic, payload })] = &said[..] else {
        panic!("{said:?}")
    };
    assert_eq!(topic, "zigbee2mqtt/kitchen/bulb/get");
    let asked: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(
        asked,
        json!({"brightness": "", "color": "", "color_temp": "", "state": ""})
    );
    assert!(z.tick(at + ASK_GAP * 2).is_empty(), "nobody else to ask");
    let mut quiet = profile(json!({"read_on_start": false}));
    listed(&mut quiet, start);
    assert!(quiet.tick(start + SETTLE).is_empty());
}

#[test]
fn a_missing_device_list_is_said() {
    let mut z = profile(json!({"base_topic": "z2m/"}));
    let start = Instant::now();
    z.connected(start);
    assert!(z.tick(start + Duration::from_secs(2)).is_empty());
    let said = z.tick(start + LIST_WAIT);
    assert!(matches!(&said[0], Happening::Hint(Some(h)) if h.contains("z2m/bridge/devices")));
}

#[test]
fn options_are_checked() {
    assert!(Zigbee2Mqtt::from_options("z", "h", &json!({"base_topic": "a/#"})).is_err());
    assert!(Zigbee2Mqtt::from_options("z", "h", &json!({"interval_ms": 5})).is_err());
    let (s, _) = Zigbee2Mqtt::from_options("", "h", &json!(null)).unwrap();
    assert_eq!((s.namespace.as_str(), s.writes), ("/zigbee", false));
    assert_eq!(s.connection.client_id, "clasp-zigbee2mqtt");
    for common in settings::COMMON {
        assert!(OPTIONS.contains(common), "{common}");
    }
}
