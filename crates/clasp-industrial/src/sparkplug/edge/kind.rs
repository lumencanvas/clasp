//! The Sparkplug type a param goes out as, and its value in that type.
//!
//! A metric's type is fixed at its birth, and changing it takes a rebirth,
//! so a type only widens: a whole number metric that gets a fraction
//! becomes a Double, and one whose value changes kind any other way becomes
//! text (JSON for what is not a string). A metric settles after at most two
//! rebirths.

use clasp_core::Value;
use srad_types::payload::DataType;
use srad_types::MetricValue;

use crate::sparkplug::value::to_clasp;

/// What a metric is born as.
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

/// A value as a metric of its kind holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Typed {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    Ints(Vec<i64>),
    Floats(Vec<f64>),
    Bools(Vec<bool>),
    Texts(Vec<String>),
}

impl Kind {
    pub fn datatype(self) -> DataType {
        match self {
            Kind::Int => DataType::Int64,
            Kind::Float => DataType::Double,
            Kind::Bool => DataType::Boolean,
            Kind::Text => DataType::String,
            Kind::Bytes => DataType::Bytes,
            Kind::Ints => DataType::Int64Array,
            Kind::Floats => DataType::DoubleArray,
            Kind::Bools => DataType::BooleanArray,
            Kind::Texts => DataType::StringArray,
        }
    }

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

    /// The kind a metric of this kind becomes to hold a value of `other`.
    pub fn with(self, other: Kind) -> Kind {
        match (self, other) {
            (a, b) if a == b => a,
            (Kind::Int, Kind::Float) | (Kind::Float, Kind::Int) => Kind::Float,
            (Kind::Ints, Kind::Floats) | (Kind::Floats, Kind::Ints) => Kind::Floats,
            _ => Kind::Text,
        }
    }

    /// `value` as a metric of this kind holds it; none for a null, and for
    /// a value the kind was not widened to take.
    pub fn encode(self, value: &Value) -> Option<Typed> {
        let float = |v: &Value| match v {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        };
        let list = |v: &Value| match v {
            Value::Array(items) => Some(items.clone()),
            _ => None,
        };
        Some(match (self, value) {
            (_, Value::Null) => return None,
            (Kind::Int, Value::Int(i)) => Typed::Int(*i),
            (Kind::Float, v) => Typed::Float(float(v)?),
            (Kind::Bool, Value::Bool(b)) => Typed::Bool(*b),
            (Kind::Text, Value::String(s)) => Typed::Text(s.clone()),
            (Kind::Text, v) => Typed::Text(serde_json::to_string(v).ok()?),
            (Kind::Bytes, Value::Bytes(b)) => Typed::Bytes(b.clone()),
            (Kind::Ints, v) => Typed::Ints(
                list(v)?
                    .iter()
                    .map(|i| match i {
                        Value::Int(i) => Some(*i),
                        _ => None,
                    })
                    .collect::<Option<_>>()?,
            ),
            (Kind::Floats, v) => Typed::Floats(list(v)?.iter().map(float).collect::<Option<_>>()?),
            (Kind::Bools, v) => {
                Typed::Bools(list(v)?.iter().map(Value::as_bool).collect::<Option<_>>()?)
            }
            (Kind::Texts, v) => Typed::Texts(
                list(v)?
                    .iter()
                    .map(|s| s.as_str().map(str::to_string))
                    .collect::<Option<_>>()?,
            ),
            _ => return None,
        })
    }

    /// What a host's command to a metric of this kind writes, given the
    /// value the router holds `now`. Text written to a metric that holds a
    /// map or a list (as JSON) is read as JSON.
    pub fn decode(self, now: &Value, value: Option<MetricValue>) -> Result<Value, String> {
        let written = to_clasp(self.datatype(), value)?.ok_or("the command has no value")?;
        match (&written, now) {
            (Value::String(text), Value::Map(_) | Value::Array(_)) => serde_json::from_str(text)
                .map_err(|_| {
                    "expects JSON, as the value is a map or a list, not plain text".to_string()
                }),
            _ => Ok(written),
        }
    }
}

#[cfg(test)]
#[path = "kind_tests.rs"]
mod tests;
