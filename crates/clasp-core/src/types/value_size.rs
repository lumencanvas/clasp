//! A rough size of a value, for limits that count bytes.

use super::Value;

impl Value {
    /// Roughly the bytes this value holds in memory: its strings and bytes
    /// in full, and a fixed amount for each scalar and container. An
    /// estimate for byte limits, not an exact or encoded size.
    pub fn approx_bytes(&self) -> usize {
        match self {
            Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => 8,
            Value::String(s) => 24 + s.len(),
            Value::Bytes(b) => 24 + b.len(),
            Value::Array(items) => 24 + items.iter().map(Value::approx_bytes).sum::<usize>(),
            Value::Map(map) => {
                48 + map
                    .iter()
                    .map(|(key, value)| 24 + key.len() + value.approx_bytes())
                    .sum::<usize>()
            }
        }
    }
}
