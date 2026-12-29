//! JSON payloads and CLASP values.

use clasp_core::Value;
use serde_json::{Map, Number, Value as Json};

/// `json` as a CLASP value: whole numbers as integers, objects as maps.
pub fn to_value(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::String(s) => Value::String(s.clone()),
        Json::Array(list) => Value::Array(list.iter().map(to_value).collect()),
        Json::Object(map) => {
            Value::Map(map.iter().map(|(k, v)| (k.clone(), to_value(v))).collect())
        }
    }
}

/// `value` as JSON; bytes as a list of numbers, a float that is not a
/// number as null.
pub fn to_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(i) => Json::Number((*i).into()),
        Value::Float(f) => Number::from_f64(*f).map_or(Json::Null, Json::Number),
        Value::String(s) => Json::String(s.clone()),
        Value::Bytes(bytes) => Json::Array(bytes.iter().map(|b| Json::from(*b)).collect()),
        Value::Array(list) => Json::Array(list.iter().map(to_json).collect()),
        Value::Map(map) => {
            let mut out = Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                out.insert(k.clone(), to_json(&map[k]));
            }
            Json::Object(out)
        }
    }
}

/// A payload as JSON, or why it is not.
pub fn parse(payload: &[u8]) -> Result<Json, String> {
    serde_json::from_slice(payload).map_err(|e| format!("not JSON: {e}"))
}

/// The text at `key` of an object.
pub fn text<'a>(json: &'a Json, key: &str) -> Option<&'a str> {
    json.get(key).and_then(Json::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_keep_their_kind_both_ways() {
        assert_eq!(to_value(&json!(3)), Value::Int(3));
        assert_eq!(to_value(&json!(2.5)), Value::Float(2.5));
        assert_eq!(to_json(&Value::Float(2.0)), json!(2.0));
        let v = to_value(&json!({"x": 0.3, "on": true, "list": [1, "a"]}));
        assert_eq!(to_json(&v), json!({"list": [1, "a"], "on": true, "x": 0.3}));
        assert_eq!(to_json(&Value::Float(f64::NAN)), Json::Null);
        assert_eq!(to_json(&Value::Bytes(vec![1, 2])), json!([1, 2]));
        assert!(parse(b"{").is_err());
    }
}
