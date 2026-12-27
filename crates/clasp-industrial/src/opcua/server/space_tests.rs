use super::*;
use std::collections::HashMap;

fn text(s: &str) -> Value {
    Value::String(s.into())
}

#[test]
fn values_as_their_kind_holds_them() {
    assert_eq!(
        to_variant(Some(Kind::Int), &Value::Int(4)),
        Variant::Double(4.0)
    );
    assert_eq!(
        to_variant(Some(Kind::Float), &Value::Int(4)),
        Variant::Double(4.0)
    );
    assert_eq!(
        to_variant(Some(Kind::Bool), &Value::Bool(true)),
        Variant::Boolean(true)
    );
    assert_eq!(
        to_variant(Some(Kind::Text), &text("warm")),
        Variant::from("warm")
    );
    assert_eq!(to_variant(None, &Value::Null), Variant::Empty);
    assert_eq!(to_variant(Some(Kind::Float), &Value::Null), Variant::Empty);
    assert_eq!(
        to_variant(
            Some(Kind::Floats),
            &Value::Array(vec![Value::Int(1), Value::Float(2.5)])
        ),
        Variant::from(vec![1.0f64, 2.5])
    );
    // A map, and a value its widened kind takes as text, are JSON.
    let map = Value::Map(HashMap::from([("on".to_string(), Value::Bool(true))]));
    assert_eq!(
        to_variant(Some(Kind::Text), &map),
        Variant::from("{\"on\":true}")
    );
    assert_eq!(
        to_variant(Some(Kind::Text), &Value::Int(3)),
        Variant::from("3")
    );
}

#[test]
fn each_kind_has_a_data_type() {
    // Every number a Double, so a type never changes under a client.
    assert_eq!(data_type(Some(Kind::Int)), (DataTypeId::Double, -1));
    assert_eq!(data_type(Some(Kind::Ints)), (DataTypeId::Double, 1));
    assert_eq!(data_type(Some(Kind::Texts)), (DataTypeId::String, 1));
    // Not typed until a value comes: any type, scalar or array.
    assert_eq!(data_type(None), (DataTypeId::BaseDataType, -2));
}

#[test]
fn a_clients_write_as_a_clasp_value() {
    let shape = |kind, json| Some(Shape { kind, json });
    assert_eq!(
        written(shape(Kind::Float, false), Some(&Variant::Double(21.5))),
        Ok(Value::Float(21.5))
    );
    assert_eq!(
        written(shape(Kind::Float, false), Some(&Variant::Int64(21))),
        Ok(Value::Float(21.0))
    );
    assert_eq!(
        written(shape(Kind::Bool, false), Some(&Variant::Boolean(true))),
        Ok(Value::Bool(true))
    );
    // Text where a map is held is read as JSON, and must be JSON.
    assert_eq!(
        written(
            shape(Kind::Text, true),
            Some(&Variant::from("{\"on\":false}"))
        ),
        Ok(Value::Map(HashMap::from([(
            "on".to_string(),
            Value::Bool(false)
        )])))
    );
    assert_eq!(
        written(shape(Kind::Text, true), Some(&Variant::from("on"))),
        Err(StatusCode::BadTypeMismatch)
    );
    // A whole number to a param that holds one is one.
    assert_eq!(
        written(shape(Kind::Int, false), Some(&Variant::Double(4.0))),
        Ok(Value::Int(4))
    );
    assert_eq!(
        written(shape(Kind::Int, false), Some(&Variant::Double(4.5))),
        Ok(Value::Float(4.5))
    );
    assert_eq!(
        written(shape(Kind::Int, false), None),
        Err(StatusCode::BadTypeMismatch)
    );
}
