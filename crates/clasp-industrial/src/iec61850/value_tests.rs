use super::*;
use iec61850_kit::client::Component;

fn named(name: &str, type_spec: TypeSpec) -> Component {
    Component {
        name: Some(name.into()),
        type_spec,
    }
}

/// An MV: `mag.f`, `q`, `t`.
fn mv() -> TypeSpec {
    TypeSpec::Structure {
        packed: false,
        components: vec![
            named(
                "mag",
                TypeSpec::Structure {
                    packed: false,
                    components: vec![named(
                        "f",
                        TypeSpec::FloatingPoint {
                            format_width: 32,
                            exponent_width: 8,
                        },
                    )],
                },
            ),
            named("q", TypeSpec::BitString(13)),
            named("t", TypeSpec::UtcTime),
        ],
    }
}

fn path(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_type_is_walked_by_name_to_a_value_and_its_quality() {
    let spec = mv();
    let (f, steps) = descend(&spec, &path(&["mag", "f"])).unwrap();
    assert!(matches!(
        f,
        TypeSpec::FloatingPoint {
            format_width: 32,
            ..
        }
    ));
    assert_eq!(steps, [0, 0]);
    assert!(descend(&spec, &path(&["mag", "i"])).is_none());
    let value = Mms::Structure(vec![
        Mms::Structure(vec![Mms::Float32(22.1)]),
        Mms::quality(Quality::default()),
        Mms::Boolean(false),
    ]);
    assert_eq!(pick(&value, &steps), Some(&Mms::Float32(22.1)));
    assert_eq!(
        quality_path(&spec, &path(&["TotW", "mag", "f"])),
        Some(path(&["q"]))
    );
    assert_eq!(
        from_mms(&Mms::Float32(22.1), Some(f)),
        Ok(Value::Float(22.1))
    );
    // A whole data object reads as a map of its parts.
    let Value::Map(map) = from_mms(&value, Some(&spec)).unwrap() else {
        panic!("a map");
    };
    assert_eq!(map["q"], Value::Int(0));
    let Value::Map(mag) = &map["mag"] else {
        panic!("a map");
    };
    assert_eq!(mag["f"], Value::Float(22.1));
    // Without a type, a list.
    assert!(matches!(from_mms(&value, None), Ok(Value::Array(_))));
}

#[test]
fn a_quality_makes_a_reading_good_uncertain_or_bad() {
    let v = Value::Float(1.0);
    assert_eq!(reading(v.clone(), None), Reading::Good(v.clone()));
    assert_eq!(
        reading(v.clone(), Some(Quality::default())),
        Reading::Good(v.clone())
    );
    let old = Quality {
        old_data: true,
        ..Quality::default()
    };
    assert_eq!(
        reading(v.clone(), Some(old)),
        Reading::Uncertain(v.clone(), "old data".into())
    );
    let doubt = Quality {
        validity: Validity::Questionable,
        source: iec61850_kit::common::Source::Substituted,
        ..Quality::default()
    };
    assert_eq!(
        reading(v.clone(), Some(doubt)),
        Reading::Uncertain(v.clone(), "questionable, substituted".into())
    );
    let bad = Quality {
        validity: Validity::Invalid,
        failure: true,
        ..Quality::default()
    };
    assert_eq!(
        reading(v, Some(bad)),
        Reading::Bad("invalid, failure".into())
    );
    // And it comes off the wire as the IED sends it.
    assert_eq!(quality(&Mms::quality(bad)), Some(bad));
}

#[test]
fn a_value_is_written_as_the_type_the_ied_gives() {
    let f32_spec = TypeSpec::FloatingPoint {
        format_width: 32,
        exponent_width: 8,
    };
    assert_eq!(to_mms(&f32_spec, &Value::Int(5)), Ok(Mms::Float32(5.0)));
    assert_eq!(
        to_mms(&TypeSpec::Integer(8), &Value::Int(-128)),
        Ok(Mms::Integer(-128))
    );
    assert!(to_mms(&TypeSpec::Integer(8), &Value::Int(128)).is_err());
    assert_eq!(
        to_mms(&TypeSpec::Unsigned(16), &Value::Int(65535)),
        Ok(Mms::Unsigned(65535))
    );
    assert!(to_mms(&TypeSpec::Unsigned(16), &Value::Int(-1)).is_err());
    assert_eq!(
        to_mms(&TypeSpec::Boolean, &Value::Bool(true)),
        Ok(Mms::Boolean(true))
    );
    assert_eq!(
        to_mms(&TypeSpec::VisibleString(-8), &Value::String("bay 1".into())),
        Ok(Mms::VisibleString("bay 1".into()))
    );
    assert!(to_mms(&TypeSpec::VisibleString(-4), &Value::String("bay 1".into())).is_err());
    // A double point: true is on (2), false off (1), or by name.
    let dbpos = TypeSpec::BitString(2);
    let on = Mms::BitString {
        unused: 6,
        bytes: vec![0x80],
    };
    assert_eq!(to_mms(&dbpos, &Value::Bool(true)), Ok(on.clone()));
    assert_eq!(to_mms(&dbpos, &Value::String("on".into())), Ok(on.clone()));
    assert_eq!(to_mms(&dbpos, &Value::Int(2)), Ok(on.clone()));
    assert_eq!(from_mms(&on, None), Ok(Value::Int(2)));
    assert_eq!(
        to_mms(&dbpos, &Value::Bool(false)),
        Ok(Mms::BitString {
            unused: 6,
            bytes: vec![0x40]
        })
    );
    assert!(to_mms(&dbpos, &Value::Int(4)).is_err());
    // An analogue set point from a number.
    let analogue = TypeSpec::Structure {
        packed: false,
        components: vec![named("f", f32_spec.clone())],
    };
    assert_eq!(
        to_mms(&analogue, &Value::Float(1.5)),
        Ok(Mms::Structure(vec![Mms::Float32(1.5)]))
    );
    // A structure from a map of all its parts.
    let pair = TypeSpec::Structure {
        packed: false,
        components: vec![
            named("a", TypeSpec::Boolean),
            named("b", TypeSpec::Integer(32)),
        ],
    };
    let map: HashMap<String, Value> =
        [("a".into(), Value::Bool(true)), ("b".into(), Value::Int(3))].into();
    assert_eq!(
        to_mms(&pair, &Value::Map(map.clone())),
        Ok(Mms::Structure(vec![Mms::Boolean(true), Mms::Integer(3)]))
    );
    let mut short = map.clone();
    short.remove("b");
    assert!(to_mms(&pair, &Value::Map(short))
        .unwrap_err()
        .contains("its part b"));
    let mut extra = map;
    extra.insert("c".into(), Value::Int(1));
    assert!(to_mms(&pair, &Value::Map(extra))
        .unwrap_err()
        .contains("no part c"));
}
