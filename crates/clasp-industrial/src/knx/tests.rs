use super::*;
use clasp_core::Value;

#[test]
fn group_addresses_in_three_two_and_one_level() {
    assert_eq!(group_address("1/2/3").unwrap().to_string(), "1/2/3");
    assert_eq!(group_address("1/515").unwrap().to_string(), "1/2/3");
    assert_eq!(group_address("2563").unwrap().to_string(), "1/2/3");
    assert!(group_address("32/0/1").unwrap_err().contains("0 to 31"));
    assert!(group_address("1/8/1").is_err());
    assert!(group_address("0/0/0").unwrap_err().contains("broadcast"));
    assert!(group_address("1-2-3").is_err());
}

#[test]
fn datapoint_types_as_ets_writes_them() {
    for text in ["9.001", "DPST-9-1", "dpst-9-1", "DPT9.001"] {
        assert_eq!(dpt(text).unwrap().number_str(), "9.001", "{text}");
    }
    assert_eq!(dpt("DPT-1").unwrap().number_str(), "1.001");
    assert!(dpt("9.999").unwrap_err().contains("not known"));
    assert!(dpt("temperature").is_err());
    let s = Source::parse("1/2/3  5.001").unwrap();
    assert_eq!(s.to_string(), "1/2/3 5.001");
    assert_eq!(Source::parse("1/2/3").unwrap().dpt, None);
    assert!(Source::parse("1/2/3 9.001 x").is_err());
}

fn round(text: &str, value: Value) -> Value {
    let dpt = dpt(text).unwrap();
    let bytes = value::encode(dpt, &value).unwrap();
    value::decode(dpt, &bytes).unwrap()
}

#[test]
fn values_as_ets_shows_them() {
    let switch = dpt("1.001").unwrap();
    assert_eq!(value::decode(switch, &[1]).unwrap(), Value::Bool(true));
    assert_eq!(value::encode(switch, &Value::Bool(false)).unwrap(), vec![0]);
    assert_eq!(value::encode(switch, &Value::Int(1)).unwrap(), vec![1]);
    assert!(value::compact(switch));
    // A temperature in 2-byte float: 21.5 C is 0x0C33.
    let temp = dpt("9.001").unwrap();
    assert_eq!(
        value::decode(temp, &[0x0C, 0x33]).unwrap(),
        Value::Float(21.5)
    );
    assert_eq!(round("9.001", Value::Float(21.5)), Value::Float(21.5));
    assert_eq!(value::unit(temp).as_deref(), Some("C"));
    // Brightness in percent, not 0 to 255.
    let scaling = dpt("5.001").unwrap();
    let Value::Float(half) = value::decode(scaling, &[128]).unwrap() else {
        panic!()
    };
    assert!((half - 50.2).abs() < 0.2, "{half}");
    assert_eq!(value::encode(scaling, &Value::Int(100)).unwrap(), vec![255]);
    assert!(!value::compact(scaling));
    assert_eq!(value::unit(scaling).as_deref(), Some("%"));
    // Counts are whole numbers.
    assert_eq!(round("7.001", Value::Int(4000)), Value::Int(4000));
    assert_eq!(round("13.001", Value::Int(-7)), Value::Int(-7));
    assert!(value::encode(dpt("7.001").unwrap(), &Value::Float(1.5)).is_err());
    assert!(value::encode(dpt("5.010").unwrap(), &Value::Int(300)).is_err());
    assert_eq!(round("14.068", Value::Float(1.25)), Value::Float(1.25));
    assert_eq!(
        round("16.000", Value::String("Hello".into())),
        Value::String("Hello".into())
    );
    // A wrong length is an error, not a guess.
    assert!(value::decode(temp, &[1]).is_err());
}

#[test]
fn settings_for_a_tunnel_or_routing() {
    let s = Settings::from_options("10.0.0.40", &serde_json::json!({})).unwrap();
    assert_eq!(s.connection, Connection::Tunnel);
    assert_eq!(s.gateway.as_deref(), Some("10.0.0.40:3671"));
    assert_eq!(s.describe(), "knx 10.0.0.40:3671");
    let s = Settings::from_options(
        "knx-ip:3700",
        &serde_json::json!({"connection": "tcp", "individual_address": "1.1.250", "read_on_start": false}),
    )
    .unwrap();
    assert_eq!(s.connection, Connection::Tcp);
    assert_eq!(s.gateway.as_deref(), Some("knx-ip:3700"));
    assert!(!s.read_on_start);
    let s = Settings::from_options("192.168.1.5", &serde_json::json!({"connection": "routing"}))
        .unwrap();
    assert_eq!(s.interface, Some("192.168.1.5".parse().unwrap()));
    assert!(Settings::from_options("", &serde_json::json!({})).is_err());
    assert!(Settings::from_options("x", &serde_json::json!({"connection": "usb"})).is_err());
    assert!(
        Settings::from_options("x", &serde_json::json!({"individual_address": "16.1.1"})).is_err()
    );
}

#[test]
fn sources_need_a_datapoint_type_unless_bool() {
    let point = |source: &str, kind: Option<&str>| PointConfig {
        name: "p".into(),
        source: source.into(),
        kind: kind.map(str::to_string),
        ..Default::default()
    };
    let resolve = |p: &PointConfig, k| KnxSources.resolve(p, k, Access::Read);
    assert_eq!(
        resolve(&point("1/2/3 9.001", None), None).unwrap(),
        Some(Kind::Float64)
    );
    assert_eq!(
        resolve(&point("1/2/3", Some("bool")), Some(Kind::Bool)).unwrap(),
        Some(Kind::Bool)
    );
    assert!(resolve(&point("1/2/3", None), None)
        .unwrap_err()
        .contains("datapoint type"));
    assert!(resolve(&point("1/2/3 9.001", Some("bool")), Some(Kind::Bool)).is_err());
    assert_eq!(resolve(&point("1/2/3 19.001", None), None).unwrap(), None);
    assert_eq!(unit_of("1/2/3 9.001").as_deref(), Some("C"));
}
