use super::*;

fn order(text: &str) -> Order {
    Order::parse(text).unwrap()
}

/// 123.456f32 is 0x42F6E979 big endian; each order is the same value laid
/// out the way devices do.
#[test]
fn a_float_reads_the_same_in_each_order() {
    let layouts = [
        ("ABCD", [0x42, 0xF6, 0xE9, 0x79]),
        ("CDAB", [0xE9, 0x79, 0x42, 0xF6]),
        ("BADC", [0xF6, 0x42, 0x79, 0xE9]),
        ("DCBA", [0x79, 0xE9, 0xF6, 0x42]),
    ];
    for (name, raw) in layouts {
        let Value::Float(f) = Kind::Float32.decode(&raw, order(name)).unwrap() else {
            panic!("{name}: not a float");
        };
        assert!((f - 123.456).abs() < 1e-4, "{name}: {f}");
        let back = Kind::Float32.encode(&Value::Float(f), order(name)).unwrap();
        assert_eq!(back, raw, "{name}");
    }
}

#[test]
fn a_word_swap_reverses_all_four_words_of_a_64_bit_value() {
    let n: i64 = 0x0102_0304_0506_0708;
    let raw = Kind::Int64.encode(&Value::Int(n), order("CDAB")).unwrap();
    assert_eq!(raw, vec![7, 8, 5, 6, 3, 4, 1, 2]);
    assert_eq!(
        Kind::Int64.decode(&raw, order("CDAB")).unwrap(),
        Value::Int(n)
    );
}

#[test]
fn integers_keep_their_sign_and_range() {
    assert_eq!(
        Kind::Int16
            .decode(&[0xFF, 0xFE], Order::BIG_ENDIAN)
            .unwrap(),
        Value::Int(-2)
    );
    assert_eq!(
        Kind::Uint16
            .decode(&[0xFF, 0xFE], Order::BIG_ENDIAN)
            .unwrap(),
        Value::Int(65534)
    );
    assert!(Kind::Uint16
        .encode(&Value::Int(70000), Order::BIG_ENDIAN)
        .unwrap_err()
        .contains("0 to 65535"));
    assert!(Kind::Int16
        .encode(&Value::String("x".into()), Order::BIG_ENDIAN)
        .is_err());
    // A float written to an integer is rounded.
    assert_eq!(
        Kind::Int16
            .encode(&Value::Float(41.6), Order::BIG_ENDIAN)
            .unwrap(),
        vec![0, 42]
    );
    // A u64 past i64 comes as a float rather than wrapping.
    assert_eq!(
        Kind::Uint64.decode(&[0xFF; 8], Order::BIG_ENDIAN).unwrap(),
        Value::Float(u64::MAX as f64)
    );
}

#[test]
fn bcd_reads_decimal_digits_and_refuses_hex_ones() {
    assert_eq!(
        Kind::Bcd16
            .decode(&[0x12, 0x34], Order::BIG_ENDIAN)
            .unwrap(),
        Value::Int(1234)
    );
    assert_eq!(
        Kind::Bcd32
            .decode(&[0x56, 0x78, 0x12, 0x34], order("CDAB"))
            .unwrap(),
        Value::Int(12345678)
    );
    assert_eq!(
        Kind::Bcd16.decode(&[0x1A, 0x00], Order::BIG_ENDIAN),
        Err("not BCD".to_string())
    );
    assert_eq!(
        Kind::Bcd16
            .encode(&Value::Int(907), Order::BIG_ENDIAN)
            .unwrap(),
        vec![0x09, 0x07]
    );
}

#[test]
fn text_stops_at_a_zero_byte_and_pads_to_whole_words() {
    let kind = Kind::String(6);
    assert_eq!(
        kind.decode(b"PUMP\0\0", Order::BIG_ENDIAN).unwrap(),
        Value::String("PUMP".into())
    );
    // Byte-swapped text, as some devices store it.
    assert_eq!(
        kind.decode(b"UPPM\0\0", order("DCBA")).unwrap(),
        Value::String("PUMP".into())
    );
    assert_eq!(
        Kind::String(5)
            .encode(&Value::String("ab".into()), Order::BIG_ENDIAN)
            .unwrap(),
        vec![b'a', b'b', 0, 0, 0, 0]
    );
    assert!(kind
        .encode(&Value::String("too long".into()), Order::BIG_ENDIAN)
        .is_err());
}

#[test]
fn a_float_that_is_not_a_number_is_not_a_value() {
    assert_eq!(
        Kind::Float32.decode(&[0x7F, 0xC0, 0, 0], Order::BIG_ENDIAN),
        Err("not a number".to_string())
    );
}

#[test]
fn a_float32_past_the_largest_is_not_written_as_infinity() {
    let e = Kind::Float32
        .encode(&Value::Float(1e39), Order::BIG_ENDIAN)
        .unwrap_err();
    assert!(e.contains("expects a number"), "{e}");
    assert!(Kind::Float32
        .encode(&Value::Float(-1e39), Order::BIG_ENDIAN)
        .is_err());
    assert!(Kind::Float32
        .encode(&Value::Float(f64::from(f32::MAX)), Order::BIG_ENDIAN)
        .is_ok());
    // A float64 takes it.
    assert!(Kind::Float64
        .encode(&Value::Float(1e39), Order::BIG_ENDIAN)
        .is_ok());
}

#[test]
fn type_names_from_plc_tools_are_taken() {
    assert_eq!(Kind::parse("REAL", None), Ok(Kind::Float32));
    assert_eq!(Kind::parse("dint", None), Ok(Kind::Int32));
    assert_eq!(Kind::parse("Word", None), Ok(Kind::Uint16));
    assert_eq!(Kind::parse("string", Some(10)), Ok(Kind::String(10)));
    // A typed protocol needs no length; register devices refuse String(0).
    assert_eq!(Kind::parse("string", None), Ok(Kind::String(0)));
    assert!(Kind::parse("complex", None).is_err());
    assert!(Order::parse("ACBD").is_err());
}

#[test]
fn a_float32_reads_as_its_shortest_decimal() {
    assert_eq!(widen(22.1), 22.1);
    assert_eq!(widen(21.734713), 21.734713);
    assert_eq!(widen(-0.5), -0.5);
    assert!(widen(f32::NAN).is_nan());
    let bytes = 22.1f32.to_be_bytes();
    assert_eq!(
        Kind::Float32.decode(&bytes, Order::default()),
        Ok(Value::Float(22.1))
    );
}

#[test]
fn a_byte_is_one_byte_signed_or_not() {
    let be = Order::BIG_ENDIAN;
    assert_eq!(Kind::parse("byte", None), Ok(Kind::Uint8));
    assert_eq!(Kind::parse("SINT", None), Ok(Kind::Int8));
    assert_eq!(Kind::Uint8.bytes(), 1);
    assert_eq!(Kind::Int8.decode(&[0xFE], be), Ok(Value::Int(-2)));
    assert_eq!(Kind::Uint8.decode(&[0xFE], be), Ok(Value::Int(254)));
    assert_eq!(Kind::Int8.encode(&Value::Int(-2), be), Ok(vec![0xFE]));
    assert_eq!(Kind::Uint8.encode(&Value::Int(254), be), Ok(vec![0xFE]));
    assert!(Kind::Uint8.encode(&Value::Int(256), be).is_err());
    assert!(Kind::Int8.encode(&Value::Int(128), be).is_err());
}
