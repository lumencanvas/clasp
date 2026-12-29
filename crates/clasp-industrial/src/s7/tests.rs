use super::*;

fn driver() -> S7Driver {
    S7Driver::new(Settings::from_options("10.0.0.7", &serde_json::json!({})).unwrap())
}

#[test]
fn the_size_letter_and_the_type_agree() {
    let d = driver();
    assert!(d.locate("DB1.DBD4", Kind::Float32).is_ok());
    assert!(d.locate("DB1.DBW8", Kind::Int16).is_ok());
    assert!(d.locate("MB0", Kind::Uint8).is_ok());
    let err = d.locate("DB1.DBW4", Kind::Float32).unwrap_err();
    assert!(err.contains("DB1.DBD4"), "{err}");
    let err = d.locate("MD10", Kind::Int16).unwrap_err();
    assert!(err.contains("MW10"), "{err}");
    let err = d.locate("DB1.DBW4", Kind::Bool).unwrap_err();
    assert!(err.contains("DB1.DBX4.0"), "{err}");
    assert!(d.locate("M0.1", Kind::Int16).is_err());
    // Bigger than a double word: the byte it starts at.
    assert!(d.locate("DB1.DBB10", Kind::String(20)).is_ok());
    assert!(d.locate("DB1.DBB16", Kind::Float64).is_ok());
    assert!(d.locate("DB1.DBD16", Kind::Float64).is_err());
    assert!(d.locate("DB1.DBB0", Kind::String(255)).is_err());
    assert!(d.locate("T5", Kind::Bcd16).is_ok());
    assert!(d.locate("C5", Kind::Float32).is_err());
}

#[test]
fn a_type_comes_from_the_size_letter_when_none_is_given() {
    let d = driver();
    assert_eq!(d.default_kind("DB1.DBX0.1"), Ok(Kind::Bool));
    assert_eq!(d.default_kind("MB1"), Ok(Kind::Uint8));
    assert_eq!(d.default_kind("IW2"), Ok(Kind::Uint16));
    assert_eq!(d.default_kind("DB3.DBD0"), Ok(Kind::Uint32));
    assert!(d.default_kind("DB3").is_err());
}

#[test]
fn data_blocks_are_areas_of_their_own() {
    let d = driver();
    let one = d.locate("DB1.DBW0", Kind::Int16).unwrap();
    let two = d.locate("DB2.DBW0", Kind::Int16).unwrap();
    assert_ne!(one.area, two.area, "a read never spans two blocks");
    assert_eq!(area_at(one.area), Area::DataBlock(1));
    let inputs = d.area(d.locate("IB0", Kind::Uint8).unwrap().area);
    assert!(inputs.readable && !inputs.writable);
    let pq = d.area(d.locate("PQW256", Kind::Int16).unwrap().area);
    assert!(!pq.readable && pq.writable);
    let timers = d.area(d.locate("T1", Kind::Uint16).unwrap().area);
    assert_eq!((timers.unit, timers.max_units), (Unit::Bytes(2), 111));
}

#[test]
fn a_string_reads_its_length_and_writes_after_its_longest_length() {
    let d = driver();
    let kind = Kind::String(10);
    assert_eq!(d.size(kind), 12);
    let raw = [10, 4, b'L', b'i', b'n', b'e', b'x', 0, 0, 0, 0, 0];
    assert_eq!(
        d.decode(kind, &raw, Order::BIG_ENDIAN),
        Ok(Value::String("Line".into()))
    );
    let err = d
        .decode(Kind::String(8), &raw[..10], Order::BIG_ENDIAN)
        .unwrap_err();
    assert!(err.contains("give the length 10"), "{err}");
    assert_eq!(
        d.encode(kind, &Value::String("Run".into()), Order::BIG_ENDIAN),
        Ok((1, vec![3, b'R', b'u', b'n']))
    );
    assert_eq!(
        d.encode(kind, &Value::String("Grüße".into()), Order::BIG_ENDIAN),
        Ok((1, vec![5, b'G', b'r', 0xFC, 0xDF, b'e']))
    );
    assert!(d
        .encode(kind, &Value::String("ab\u{20AC}".into()), Order::BIG_ENDIAN)
        .is_err());
    assert!(d
        .encode(kind, &Value::String("x".repeat(11)), Order::BIG_ENDIAN)
        .is_err());
}
