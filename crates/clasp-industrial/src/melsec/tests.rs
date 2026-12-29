use super::*;
use serde_json::json;

fn driver(options: serde_json::Value) -> MelsecDriver {
    MelsecDriver::new(Settings::from_options("10.0.0.9:5000", &options).unwrap())
}

#[test]
fn points_fit_their_devices() {
    let d = driver(json!({}));
    assert!(d.locate("M0", Kind::Bool).is_ok());
    assert!(d.locate("D100", Kind::Int16).is_ok());
    assert!(d.locate("D100", Kind::Float32).is_ok());
    assert!(d.locate("D100.F", Kind::Bool).is_ok());
    assert!(d.locate("ZR1200", Kind::Uint32).is_ok());
    let err = d.locate("M0", Kind::Int16).unwrap_err();
    assert!(err.contains("a bool"), "{err}");
    let err = d.locate("D100", Kind::Bool).unwrap_err();
    assert!(err.contains("D100.0"), "{err}");
    let err = d.locate("D100", Kind::Uint8).unwrap_err();
    assert!(err.contains("16-bit"), "{err}");
    assert!(d.locate("D100.3", Kind::Int16).is_err());
    assert!(d.locate("Q5", Kind::Int16).is_err());
}

#[test]
fn a_type_comes_from_the_device_when_none_is_given() {
    let d = driver(json!({}));
    assert_eq!(d.default_kind("X1F"), Ok(Kind::Bool));
    assert_eq!(d.default_kind("D5.1"), Ok(Kind::Bool));
    assert_eq!(d.default_kind("D5"), Ok(Kind::Int16));
    assert_eq!(d.default_kind("TN3"), Ok(Kind::Int16));
}

#[test]
fn each_device_is_an_area_and_inputs_are_not_written() {
    let d = driver(json!({}));
    let m = d.area(d.locate("M0", Kind::Bool).unwrap().area);
    assert_eq!((m.unit, m.max_units), (Unit::Bit, MAX_BITS));
    let dd = d.area(d.locate("D0", Kind::Int16).unwrap().area);
    assert_eq!((dd.unit, dd.max_units), (Unit::Bytes(2), MAX_WORDS));
    assert!(dd.writable);
    assert!(!d.area(d.locate("X0", Kind::Bool).unwrap().area).writable);
    assert_ne!(
        d.locate("D0", Kind::Int16).unwrap().area,
        d.locate("W0", Kind::Int16).unwrap().area
    );
}

#[test]
fn a_32_bit_value_is_low_word_first() {
    let d = driver(json!({}));
    // 0x12345678 as the CPU holds it: D0 = 0x5678, D1 = 0x1234, each word
    // handed over most significant byte first.
    let raw = [0x56, 0x78, 0x12, 0x34];
    assert_eq!(
        d.decode(Kind::Uint32, &raw, Order::default()),
        Ok(Value::Int(0x1234_5678))
    );
    let (skip, bytes) = d
        .encode(Kind::Uint32, &Value::Int(0x1234_5678), Order::default())
        .unwrap();
    assert_eq!((skip, bytes.as_slice()), (0, &raw[..]));
    let f = 21.5f32.to_bits();
    let raw = [(f >> 8) as u8, f as u8, (f >> 24) as u8, (f >> 16) as u8];
    assert_eq!(
        d.decode(Kind::Float32, &raw, Order::default()),
        Ok(Value::Float(21.5))
    );
}

#[test]
fn a_string_is_two_characters_to_a_word_the_first_in_the_low_byte() {
    let d = driver(json!({}));
    let kind = Kind::String(5);
    assert_eq!(d.size(kind), 6);
    // "ABC" in D0..D2: D0 = 0x4241 ("AB"), D1 = 0x0043 ("C").
    let raw = [0x42, 0x41, 0x00, 0x43, 0, 0];
    assert_eq!(
        d.decode(kind, &raw, Order::default()),
        Ok(Value::String("ABC".into()))
    );
    let (_, bytes) = d
        .encode(kind, &Value::String("ABC".into()), Order::default())
        .unwrap();
    assert_eq!(bytes, raw);
    assert!(d
        .encode(kind, &Value::String("TOOLONG".into()), Order::default())
        .is_err());
}

#[test]
fn settings_say_what_is_wrong() {
    let err = Settings::from_options("10.0.0.9", &json!({})).unwrap_err();
    assert!(err.contains("10.0.0.9:5000"), "{err}");
    let s = Settings::from_options(
        "plc:5001",
        &json!({"series": "fx5", "transport": "udp", "frame": "4e", "code": "ascii",
                "module_io": "03E0", "station": 1, "timeout_ms": 500}),
    )
    .unwrap();
    assert_eq!(s.options.series, melsec::Series::IqF);
    assert_eq!(s.options.transport, melsec::Transport::Udp);
    assert_eq!(s.options.frame, melsec::Frame::E4);
    assert_eq!(s.options.code, melsec::Code::Ascii);
    assert_eq!(s.options.target.module_io, 0x03E0);
    assert_eq!(s.options.target.station, 1);
    assert!(Settings::from_options("plc:5001", &json!({"code": "hex"})).is_err());
    assert!(Settings::from_options("plc:5001", &json!({"series": "fx3"})).is_err());
    // X and Y are octal on an iQ-F.
    let d = MelsecDriver::new(s);
    assert!(d.locate("X8", Kind::Bool).is_err());
    assert!(d.locate("X17", Kind::Bool).is_ok());
}
