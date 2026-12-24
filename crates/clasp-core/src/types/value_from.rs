//! Conversions into [`Value`] from collections and from JSON, so a map or a
//! list can be passed wherever an `impl Into<Value>` is taken:
//! `client.set("/light", json!({"r": 255, "on": true}))`.

use super::Value;
use std::collections::HashMap;

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(items: Vec<T>) -> Self {
        Value::Array(items.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Value>> From<HashMap<String, T>> for Value {
    fn from(entries: HashMap<String, T>) -> Self {
        Value::Map(entries.into_iter().map(|(k, v)| (k, v.into())).collect())
    }
}

/// A JSON number becomes an `Int` when it fits in an `i64`, otherwise a
/// `Float`; objects become maps and arrays become arrays.
impl From<serde_json::Value> for Value {
    fn from(json: serde_json::Value) -> Self {
        match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            serde_json::Value::String(s) => Value::String(s),
            serde_json::Value::Array(items) => items.into(),
            serde_json::Value::Object(entries) => {
                Value::Map(entries.into_iter().map(|(k, v)| (k, v.into())).collect())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_maps_to_values() {
        let value: Value = json!({
            "on": true,
            "level": 3,
            "gain": 0.5,
            "big": 18446744073709551615u64,
            "name": "spot",
            "tags": ["a", null],
        })
        .into();
        let Value::Map(map) = value else {
            panic!("expected a map, got {value:?}");
        };
        assert_eq!(map["on"], Value::Bool(true));
        assert_eq!(map["level"], Value::Int(3));
        assert_eq!(map["gain"], Value::Float(0.5));
        assert_eq!(map["big"], Value::Float(18446744073709551615u64 as f64));
        assert_eq!(map["name"], Value::String("spot".into()));
        assert_eq!(
            map["tags"],
            Value::Array(vec![Value::String("a".into()), Value::Null])
        );
    }

    #[test]
    fn vecs_and_maps_convert_their_items() {
        assert_eq!(
            Value::from(vec![1.0, 2.0]),
            Value::Array(vec![Value::Float(1.0), Value::Float(2.0)])
        );
        let map: HashMap<String, i32> = HashMap::from([("x".to_string(), 1)]);
        assert_eq!(
            Value::from(map),
            Value::Map(HashMap::from([("x".to_string(), Value::Int(1))]))
        );
    }
}
