use super::*;
use serde_json::json;

fn driver() -> FinsDriver {
    FinsDriver::new(Settings::from_options("10.0.0.9", &json!({})).unwrap())
}

#[test]
fn points_fit_their_areas() {
    let d = driver();
    assert!(d.locate("D100", Kind::Int16).is_ok());
    assert!(d.locate("D100", Kind::Float32).is_ok());
    assert!(d.locate("W10.03", Kind::Bool).is_ok());
    assert!(d.locate("0.01", Kind::Bool).is_ok());
    assert!(d.locate("E0_100", Kind::Uint32).is_ok());
    assert!(d.locate("T5", Kind::Bool).is_ok());
    assert!(d.locate("T5", Kind::Uint16).is_ok());
    let err = d.locate("W10.03", Kind::Int16).unwrap_err();
    assert!(err.contains("a bool"), "{err}");
    let err = d.locate("D100", Kind::Bool).unwrap_err();
    assert!(err.contains("D100.00"), "{err}");
    let err = d.locate("D100", Kind::Uint8).unwrap_err();
    assert!(err.contains("16-bit"), "{err}");
    assert!(d.locate("X5", Kind::Int16).is_err());
}

#[test]
fn a_type_comes_from_the_address_when_none_is_given() {
    let d = driver();
    assert_eq!(d.default_kind("W0.01"), Ok(Kind::Bool));
    assert_eq!(d.default_kind("D5"), Ok(Kind::Int16));
    assert_eq!(d.default_kind("T3"), Ok(Kind::Uint16));
}

#[test]
fn flags_and_system_words_are_areas_of_their_own_and_not_written() {
    let d = driver();
    let area = |source: &str, kind: Kind| d.area(d.locate(source, kind).unwrap().area);
    let flags = area("C3", Kind::Bool);
    assert_eq!((flags.unit, flags.writable), (Unit::Bit, false));
    let pv = area("C3", Kind::Uint16);
    assert_eq!((pv.unit, pv.writable), (Unit::Bytes(2), true));
    assert!(!area("A100", Kind::Uint16).writable);
    assert!(area("A448", Kind::Uint16).writable);
    assert_ne!(
        d.locate("A447", Kind::Uint16).unwrap().area,
        d.locate("A448", Kind::Uint16).unwrap().area
    );
    assert_ne!(
        d.locate("E0_0", Kind::Int16).unwrap().area,
        d.locate("E1_0", Kind::Int16).unwrap().area
    );
    for id in [
        CIO,
        WORK,
        HOLDING,
        AUX,
        DM,
        EM_CURRENT,
        TIMER,
        COUNTER,
        EM + 3,
    ] {
        let (area, flag) = area_of(id);
        let address = Address {
            area,
            word: if id == AUX { 500 } else { 0 },
            bit: None,
        };
        assert_eq!(area_id(&address, flag), id, "{area:?}");
    }
}

#[test]
fn a_32_bit_value_is_low_word_first() {
    let d = driver();
    // 0x12345678 as the CPU holds it: D0 = 0x5678, D1 = 0x1234.
    let raw = [0x56, 0x78, 0x12, 0x34];
    assert_eq!(
        d.decode(Kind::Uint32, &raw, Order::default()),
        Ok(Value::Int(0x1234_5678))
    );
    let (skip, bytes) = d
        .encode(Kind::Uint32, &Value::Int(0x1234_5678), Order::default())
        .unwrap();
    assert_eq!((skip, bytes.as_slice()), (0, &raw[..]));
}

#[test]
fn a_string_is_two_characters_to_a_word_the_first_in_the_high_byte() {
    let d = driver();
    let kind = Kind::String(5);
    assert_eq!(d.size(kind), 6);
    // "ABC" in D0..D2: D0 = 0x4142 ("AB"), D1 = 0x4300 ("C").
    let raw = [0x41, 0x42, 0x43, 0x00, 0, 0];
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
fn settings_add_the_port_and_say_what_is_wrong() {
    let s = Settings::from_options("10.0.0.9", &json!({})).unwrap();
    assert_eq!(s.addr, "10.0.0.9:9600");
    assert_eq!(s.options.transport, fins::Transport::Udp);
    assert_eq!(
        Settings::from_options("::1", &json!({})).unwrap().addr,
        "[::1]:9600"
    );
    let s = Settings::from_options(
        "plc:9601",
        &json!({"transport": "TCP", "node": 10, "local_node": 20, "network": 1,
                "unit": 0, "timeout_ms": 500}),
    )
    .unwrap();
    assert_eq!(s.addr, "plc:9601");
    assert_eq!(s.options.transport, fins::Transport::Tcp);
    assert_eq!((s.options.node, s.options.local_node), (Some(10), Some(20)));
    assert_eq!(s.options.network, 1);
    assert!(Settings::from_options("plc", &json!({"transport": "serial"})).is_err());
    let err = Settings::from_options("plc", &json!({"node": 0})).unwrap_err();
    assert!(err.contains("1 to 254"), "{err}");
}
