//! What a value looks like, for a protocol that types each variable once
//! (a Sparkplug metric at its birth, an OPC UA variable's DataType).
//!
//! A type only widens: a whole number that gets a fraction becomes a
//! float, and one whose value changes kind any other way becomes text
//! (JSON for what is not a string).

use clasp_core::Value;

/// The type a value is carried as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Int,
    Float,
    Bool,
    Text,
    Bytes,
    Ints,
    Floats,
    Bools,
    Texts,
}

impl Kind {
    /// The kind `value` needs; none for a null or an empty list, which say
    /// nothing about it.
    pub fn of(value: &Value) -> Option<Kind> {
        Some(match value {
            Value::Null => return None,
            Value::Int(_) => Kind::Int,
            Value::Float(_) => Kind::Float,
            Value::Bool(_) => Kind::Bool,
            Value::String(_) | Value::Map(_) => Kind::Text,
            Value::Bytes(_) => Kind::Bytes,
            Value::Array(items) if items.is_empty() => return None,
            Value::Array(items) => {
                let all = |f: fn(&Value) -> bool| items.iter().all(f);
                if all(|v| matches!(v, Value::Int(_))) {
                    Kind::Ints
                } else if all(|v| matches!(v, Value::Int(_) | Value::Float(_))) {
                    Kind::Floats
                } else if all(|v| matches!(v, Value::Bool(_))) {
                    Kind::Bools
                } else if all(|v| matches!(v, Value::String(_))) {
                    Kind::Texts
                } else {
                    Kind::Text
                }
            }
        })
    }

    /// The kind a variable of this kind becomes to hold a value of `other`.
    pub fn with(self, other: Kind) -> Kind {
        match (self, other) {
            (a, b) if a == b => a,
            (Kind::Int, Kind::Float) | (Kind::Float, Kind::Int) => Kind::Float,
            (Kind::Ints, Kind::Floats) | (Kind::Floats, Kind::Ints) => Kind::Floats,
            _ => Kind::Text,
        }
    }
}
