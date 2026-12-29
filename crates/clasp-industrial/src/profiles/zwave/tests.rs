use super::*;

fn profile(options: Json) -> ZwaveJsUi {
    ZwaveJsUi::from_options("zw", "127.0.0.1", &options)
        .unwrap()
        .1
}

/// A `getNodes` answer: a dimmer with a scene button, a meter with no
/// name that is dead, a sensor asleep.
pub(crate) fn nodes() -> Json {
    let number = |cc: u64, class: &str, property: &str, value: Json| {
        json!({"id": format!("{cc}-0-{property}"), "nodeId": 0, "commandClass": cc,
               "commandClassName": class, "endpoint": 0, "property": property,
               "propertyName": property, "type": "number", "readable": true,
               "writeable": false, "value": value})
    };
    let mut target = number(38, "Multilevel Switch", "targetValue", json!(40));
    target["writeable"] = json!(true);
    target["min"] = json!(0);
    target["max"] = json!(99);
    target["label"] = json!("Target value");
    let mut scene = number(91, "Central Scene", "scene", Json::Null);
    scene["id"] = json!("91-0-scene-001");
    scene["propertyKey"] = json!("001");
    scene["stateless"] = json!(true);
    scene["states"] = json!([{"value": 0, "text": "KeyPressed"}]);
    let mut meter = number(50, "Meter", "value", json!(1.5));
    meter["id"] = json!("50-0-value-65537");
    meter["propertyKey"] = json!(65537);
    meter["propertyKeyName"] = json!("Electric_kWh_Consumed");
    meter["unit"] = json!("kWh");
    json!({"success": true, "message": "Success zwave api call", "result": [
        {"id": 2, "name": "dimmer", "loc": "kitchen", "status": "Alive", "values": {
            "38-0-currentValue": number(38, "Multilevel Switch", "currentValue", json!(40)),
            "38-0-targetValue": target,
            "32-0-currentValue": number(32, "Basic", "currentValue", json!(40)),
            "91-0-scene-001": scene}},
        {"id": 3, "name": "", "loc": "", "status": "Dead", "values": {"50-0-value-65537": meter}},
        {"id": 4, "name": "sensor", "loc": "", "status": "Asleep", "values": {
            "49-0-Air temperature": number(49, "Multilevel Sensor", "Air temperature", json!(20.5))}}
    ], "origin": {"args": []}})
}

const API: &str = "zwave/_CLIENTS/ZWAVE_GATEWAY-home/api";

fn listed() -> ZwaveJsUi {
    let mut z = profile(json!({"gateway_name": "home"}));
    let now = Instant::now();
    z.connected(now);
    z.message(
        &format!("{API}/getNodes"),
        nodes().to_string().as_bytes(),
        now,
    );
    z
}

fn one(said: Vec<Happening>) -> Happening {
    let [happening] = &said[..] else {
        panic!("{said:?}")
    };
    happening.clone()
}

#[test]
fn the_gateway_is_found_and_asked_for_its_nodes() {
    let mut z = profile(json!(null));
    let start = Instant::now();
    assert_eq!(
        z.connected(start),
        vec![Happening::Send(Out::Subscribe(vec!["zwave/#".into()]))]
    );
    assert!(z.tick(start + Duration::from_secs(1)).is_empty());
    // Not heard from: the names it has unless renamed.
    let said = z.tick(start + NAME_WAIT);
    let topics: Vec<&str> = said
        .iter()
        .filter_map(|h| match h {
            Happening::Send(Out::Publish { topic, .. }) => Some(topic.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        topics,
        [
            "zwave/_CLIENTS/ZWAVE_GATEWAY-zwave-js-ui/api/getNodes/set",
            "zwave/_CLIENTS/ZWAVE_GATEWAY-zwavejs2mqtt/api/getNodes/set"
        ]
    );
    let mut z = profile(json!(null));
    z.connected(start);
    let said = z.message(
        "zwave/_CLIENTS/ZWAVE_GATEWAY-home/status",
        br#"{"value":true,"time":1}"#,
        start,
    );
    assert_eq!(
        said,
        vec![
            Happening::Send(Out::json(
                format!("{API}/getNodes/set"),
                &json!({"args": []})
            )),
            Happening::Source(true)
        ]
    );
    assert_eq!(
        z.message(
            "zwave/_CLIENTS/ZWAVE_GATEWAY-home/status",
            br#"{"value":false}"#,
            start
        ),
        vec![Happening::Source(false)]
    );
    // Another gateway on the same prefix is not this one.
    assert!(z
        .message(
            "zwave/_CLIENTS/ZWAVE_GATEWAY-other/status",
            br#"{"value":false}"#,
            start
        )
        .is_empty());
}

#[test]
fn the_node_list_describes_every_value() {
    let mut z = profile(json!({"gateway_name": "home"}));
    let now = Instant::now();
    z.connected(now);
    let said = z.message(
        &format!("{API}/getNodes"),
        nodes().to_string().as_bytes(),
        now,
    );
    assert_eq!(said[0], Happening::Hint(None));
    let Happening::Devices(list) = &said[1] else {
        panic!("{said:?}")
    };
    let mut names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["kitchen/dimmer", "nodeID_3", "sensor"]);
    let dimmer = list.iter().find(|d| d.key == "2").unwrap();
    let target = dimmer
        .points
        .iter()
        .find(|p| p.key == "38-0-targetValue")
        .unwrap();
    assert_eq!(target.path, "Multilevel Switch/targetValue");
    assert_eq!(
        (target.datatype, target.range, target.writable),
        ("f64", Some((0.0, 99.0)), true)
    );
    let scene = dimmer
        .points
        .iter()
        .find(|p| p.key == "91-0-scene-001")
        .unwrap();
    assert!(scene.event);
    assert_eq!(scene.path, "Central Scene/scene/001");
    let meter = &list.iter().find(|d| d.key == "3").unwrap().points[0];
    assert_eq!(meter.path, "Meter/value/Electric_kWh_Consumed");
    assert!(said.contains(&Happening::Online("3".into(), false)), "dead");
    assert!(
        said.contains(&Happening::Online("4".into(), true)),
        "asleep is not offline"
    );
    assert!(said.contains(&Happening::Values(
        "3".into(),
        vec![("50-0-value-65537".into(), Ok(Value::Float(1.5)))]
    )));
    let refused = json!({"success": false, "message": "Z-Wave client not connected"});
    let said = z.message(
        &format!("{API}/getNodes"),
        refused.to_string().as_bytes(),
        now,
    );
    assert!(matches!(&said[0], Happening::Hint(Some(h)) if h.contains("not connected")));
}

#[test]
fn valueid_topics_are_found_however_the_node_is_named() {
    let mut z = listed();
    let now = Instant::now();
    let current = Happening::Values(
        "2".into(),
        vec![("38-0-currentValue".into(), Ok(Value::Float(55.0)))],
    );
    for topic in [
        "zwave/kitchen/2/38/0/currentValue",
        "zwave/2/38/0/currentValue",
        "zwave/kitchen/dimmer/38/0/currentValue",
    ] {
        assert_eq!(
            one(z.message(topic, br#"{"time":1,"value":55}"#, now)),
            current,
            "{topic}"
        );
    }
    // Just the value, as one payload type sends it.
    assert_eq!(
        one(z.message("zwave/2/38/0/currentValue", b"55", now)),
        current
    );
    assert_eq!(
        one(z.message("zwave/3/50/0/value/65537", br#"{"value":2.25}"#, now)),
        Happening::Values(
            "3".into(),
            vec![("50-0-value-65537".into(), Ok(Value::Float(2.25)))]
        )
    );
    // A property with a space, as the gateway writes it in a topic.
    assert!(matches!(
        one(z.message("zwave/4/49/0/Air_temperature", br#"{"value":19}"#, now)),
        Happening::Values(n, _) if n == "4"
    ));
}

#[test]
fn named_topics_tell_classes_apart() {
    let mut z = listed();
    let now = Instant::now();
    let said = one(z.message(
        "zwave/kitchen/dimmer/switch_multilevel/endpoint_0/currentValue",
        br#"{"value":10}"#,
        now,
    ));
    assert!(matches!(&said, Happening::Values(_, v) if v[0].0 == "38-0-currentValue"));
    let said = one(z.message(
        "zwave/dimmer/basic/endpoint_0/currentValue",
        br#"{"value":10}"#,
        now,
    ));
    assert!(matches!(&said, Happening::Values(_, v) if v[0].0 == "32-0-currentValue"));
}

#[test]
fn a_scene_press_is_an_event_and_its_reset_nothing() {
    let mut z = listed();
    let now = Instant::now();
    assert_eq!(
        one(z.message("zwave/2/91/0/scene/001", br#"{"time":1,"value":0}"#, now)),
        Happening::Event("2".into(), "91-0-scene-001".into(), Value::Int(0))
    );
    assert!(z
        .message("zwave/2/91/0/scene/001", br#"{"time":2}"#, now)
        .is_empty());
}

#[test]
fn a_dead_node_is_offline_and_a_sleeping_one_is_not() {
    let mut z = listed();
    let now = Instant::now();
    assert_eq!(
        z.message(
            "zwave/kitchen/dimmer/status",
            br#"{"value":false,"status":"Dead"}"#,
            now
        ),
        vec![Happening::Online("2".into(), false)]
    );
    assert!(z.message("zwave/sensor/status", b"false", now).is_empty());
    assert_eq!(
        z.message(
            "zwave/4/status",
            br#"{"value":false,"status":"Asleep"}"#,
            now
        ),
        vec![Happening::Online("4".into(), true)]
    );
}

#[test]
fn writes_go_through_the_api_and_its_answer_counts() {
    let mut z = listed();
    let now = Instant::now();
    let w = z.write("2", "38-0-targetValue", &Value::Int(70)).unwrap();
    assert_eq!(w.confirm, Confirm::Answer(1));
    let Out::Publish { topic, payload } = &w.out[0] else {
        panic!("{w:?}")
    };
    assert_eq!(topic, &format!("{API}/writeValue/set"));
    let body: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(
        body,
        json!({"args": [{"nodeId": 2, "commandClass": 38, "endpoint": 0, "property": "targetValue"}, 70],
               "clasp": 1})
    );
    assert!(z
        .write("2", "38-0-targetValue", &Value::Int(120))
        .unwrap_err()
        .contains("above"));
    let answer = |status: u64| {
        json!({"success": true, "result": {"status": status}, "origin": {"args": [], "clasp": 1}})
            .to_string()
    };
    let topic = format!("{API}/writeValue");
    assert_eq!(
        one(z.message(&topic, answer(255).as_bytes(), now)),
        Happening::Answer(1, Ok(()))
    );
    assert_eq!(
        one(z.message(&topic, answer(2).as_bytes(), now)),
        Happening::Answer(1, Err("the node refused it".into()))
    );
    let w = z.write("3", "50-0-value-65537", &Value::Int(0)).unwrap();
    let Out::Publish { payload, .. } = &w.out[0] else {
        panic!("{w:?}")
    };
    let body: Json = serde_json::from_slice(payload).unwrap();
    assert_eq!(
        body["args"][0]["propertyKey"],
        json!(65537),
        "the key as it was"
    );
}

#[test]
fn a_whole_value_id_describes_a_value_not_listed() {
    let mut z = listed();
    let now = Instant::now();
    let payload = json!({"id": "37-0-currentValue", "nodeId": 2, "commandClass": 37,
        "commandClassName": "Binary Switch", "endpoint": 0, "property": "currentValue",
        "propertyName": "currentValue", "type": "boolean", "readable": true, "writeable": false,
        "value": true});
    let said = z.message(
        "zwave/2/37/0/currentValue",
        payload.to_string().as_bytes(),
        now,
    );
    assert!(
        matches!(&said[0], Happening::Device(d) if d.points.iter().any(|p| p.key == "37-0-currentValue"))
    );
    assert_eq!(
        said[1],
        Happening::Values(
            "2".into(),
            vec![("37-0-currentValue".into(), Ok(Value::Bool(true)))]
        )
    );
}

#[test]
fn a_topic_not_listed_asks_for_the_nodes_again_once() {
    let mut z = listed();
    let later = Instant::now() + RELIST_GAP;
    let said = z.message("zwave/9/37/0/currentValue", br#"{"value":true}"#, later);
    assert!(
        matches!(&said[0], Happening::Send(Out::Publish { topic, .. }) if topic.ends_with("getNodes/set"))
    );
    let again = later + RELIST_GAP;
    assert!(z
        .message("zwave/9/37/0/currentValue", br#"{"value":true}"#, again)
        .is_empty());
    assert!(z.message("zwave/2/lastActive", b"1", again).is_empty());
}
