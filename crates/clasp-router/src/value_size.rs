//! Rough memory and wire size of values, for limits that count bytes.

use clasp_core::Value;

/// Roughly the bytes `value` holds: its strings and bytes in full, and a
/// fixed amount for each scalar and container.
pub(crate) fn value_bytes(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => 8,
        Value::String(s) => 24 + s.len(),
        Value::Bytes(b) => 24 + b.len(),
        Value::Array(items) => 24 + items.iter().map(value_bytes).sum::<usize>(),
        Value::Map(map) => {
            48 + map
                .iter()
                .map(|(key, value)| 24 + key.len() + value_bytes(value))
                .sum::<usize>()
        }
    }
}
