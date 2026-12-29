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
        written(shape(Kind::Text, true), Some(&Variant::from("on"))).map_err(|e| e.0),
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
        written(shape(Kind::Int, false), None).map_err(|e| e.0),
        Err(StatusCode::BadTypeMismatch)
    );
}

#[test]
fn a_write_keeps_to_the_variables_shape() {
    let shape = |kind| Some(Shape { kind, json: false });
    let refused = |shape, v: Variant| written(shape, Some(&v)).map_err(|e| e.0);
    // A list to a scalar, or a scalar to a list: the server checks only
    // the element type.
    assert_eq!(
        refused(shape(Kind::Float), Variant::from(vec![1.0f64, 2.0])),
        Err(StatusCode::BadTypeMismatch)
    );
    assert_eq!(
        refused(shape(Kind::Floats), Variant::Double(1.0)),
        Err(StatusCode::BadTypeMismatch)
    );
    assert_eq!(
        refused(shape(Kind::Floats), Variant::from(vec![1.0f64])),
        Ok(Value::Array(vec![Value::Float(1.0)]))
    );
    // A client does not clear a param.
    let why = written(shape(Kind::Float), Some(&Variant::Empty))
        .unwrap_err()
        .1;
    assert!(why.contains("clear"), "{why}");
    assert!(written(None, Some(&Variant::Empty)).is_err());
    // Untyped yet: whatever it is given.
    assert_eq!(refused(None, Variant::Double(5.0)), Ok(Value::Float(5.0)));
}
