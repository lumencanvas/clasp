//! MQTT payloads as CLASP values: JSON when the payload parses as JSON,
//! text otherwise, and back.

use clasp_core::Value;
use std::collections::HashMap;

/// Convert MQTT payload to CLASP Value
pub(super) fn mqtt_payload_to_value(payload: &[u8]) -> Value {
    if let Ok(text) = std::str::from_utf8(payload) {
        // Try JSON first
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
            return json_to_clasp_value(json);
        }
        // Try as number
        if let Ok(f) = text.parse::<f64>() {
            return Value::Float(f);
        }
        // Try as bool
        match text {
            "true" => return Value::Bool(true),
            "false" => return Value::Bool(false),
            _ => {}
        }
        // Return as string
        return Value::String(text.to_string());
    }
    Value::Bytes(payload.to_vec())
}

/// Convert serde JSON to CLASP Value
fn json_to_clasp_value(json: serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::Null
            }
        }
        serde_json::Value::String(s) => Value::String(s),
        serde_json::Value::Array(arr) => {
            Value::Array(arr.into_iter().map(json_to_clasp_value).collect())
        }
        serde_json::Value::Object(obj) => {
            let map: HashMap<String, Value> = obj
                .into_iter()
                .map(|(k, v)| (k, json_to_clasp_value(v)))
                .collect();
            Value::Map(map)
        }
    }
}

/// Convert CLASP Value to MQTT payload bytes
pub(super) fn value_to_mqtt_payload(value: &Value) -> Vec<u8> {
    match value {
        Value::Null => b"null".to_vec(),
        Value::Bool(b) => (if *b { "true" } else { "false" }).as_bytes().to_vec(),
        Value::Int(i) => i.to_string().into_bytes(),
        Value::Float(f) => f.to_string().into_bytes(),
        Value::String(s) => s.as_bytes().to_vec(),
        Value::Bytes(b) => b.clone(),
        Value::Array(_) | Value::Map(_) => {
            serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec())
        }
    }
}
