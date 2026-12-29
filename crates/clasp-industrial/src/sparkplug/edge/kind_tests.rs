use super::*;
use std::collections::HashMap;

fn list(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

#[test]
fn each_value_has_a_kind_and_nulls_and_empty_lists_have_none() {
    assert_eq!(Kind::of(&Value::Int(3)), Some(Kind::Int));
    assert_eq!(Kind::of(&Value::Float(0.5)), Some(Kind::Float));
    assert_eq!(Kind::of(&Value::String("on".into())), Some(Kind::Text));
    assert_eq!(Kind::of(&Value::Map(HashMap::new())), Some(Kind::Text));
    assert_eq!(Kind::of(&Value::Bytes(vec![1])), Some(Kind::Bytes));
    assert_eq!(
        Kind::of(&list(&[Value::Int(1), Value::Int(2)])),
        Some(Kind::Ints)
    );
    assert_eq!(
        Kind::of(&list(&[Value::Int(1), Value::Float(2.5)])),
        Some(Kind::Floats)
    );
    assert_eq!(
        Kind::of(&list(&[Value::Int(1), Value::String("a".into())])),
        Some(Kind::Text)
    );
    assert_eq!(Kind::of(&Value::Null), None);
    assert_eq!(Kind::of(&list(&[])), None);
}

#[test]
fn a_kind_only_widens() {
    assert_eq!(Kind::Int.with(Kind::Float), Kind::Float);
    assert_eq!(Kind::Float.with(Kind::Int), Kind::Float);
    assert_eq!(Kind::Ints.with(Kind::Floats), Kind::Floats);
    assert_eq!(Kind::Bool.with(Kind::Int), Kind::Text);
    assert_eq!(Kind::Text.with(Kind::Int), Kind::Text);
    assert_eq!(Kind::Bytes.with(Kind::Bytes), Kind::Bytes);
}

#[test]
fn values_go_out_in_their_metrics_kind() {
    assert_eq!(Kind::Float.encode(&Value::Int(3)), Some(Typed::Float(3.0)));
    assert_eq!(
        Kind::Floats.encode(&list(&[Value::Int(1), Value::Float(0.5)])),
        Some(Typed::Floats(vec![1.0, 0.5]))
    );
    assert_eq!(
        Kind::Text.encode(&Value::Int(7)),
        Some(Typed::Text("7".into()))
    );
    let map = Value::Map(HashMap::from([("on".to_string(), Value::Bool(true))]));
    assert_eq!(
        Kind::Text.encode(&map),
        Some(Typed::Text(r#"{"on":true}"#.into()))
    );
    assert_eq!(Kind::Int.encode(&Value::Null), None);
    assert_eq!(Kind::Ints.encode(&list(&[])), Some(Typed::Ints(vec![])));
    assert_eq!(Kind::Ints.encode(&list(&[Value::Float(1.5)])), None);
    assert_eq!(Kind::Bool.encode(&Value::Int(1)), None);
}

#[test]
fn a_command_writes_a_value_of_the_metrics_kind() {
    let int = MetricValue::from(650i64);
    assert_eq!(
        Kind::Int.decode(&Value::Int(500), Some(int)),
        Ok(Value::Int(650))
    );
    let double = MetricValue::from(0.25f64);
    assert_eq!(
        Kind::Float.decode(&Value::Int(0), Some(double)),
        Ok(Value::Float(0.25))
    );
    let text = || MetricValue::from(String::from(r#"{"on":false}"#));
    let map = Value::Map(HashMap::from([("on".to_string(), Value::Bool(true))]));
    assert_eq!(
        Kind::Text.decode(&map, Some(text())),
        Ok(Value::Map(HashMap::from([(
            "on".to_string(),
            Value::Bool(false)
        )])))
    );
    assert_eq!(
        Kind::Text.decode(&Value::String("x".into()), Some(text())),
        Ok(Value::String(r#"{"on":false}"#.into()))
    );
    let plain = MetricValue::from(String::from("not json"));
    assert!(Kind::Text
        .decode(&map, Some(plain))
        .unwrap_err()
        .contains("expects JSON"));
    assert!(Kind::Int.decode(&Value::Int(1), None).is_err());
}
