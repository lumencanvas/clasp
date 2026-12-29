//! PubSub values as CLASP values: Variants from UADP, plain JSON from a
//! broker, and what a status code says about a field.

use clasp_core::Value;
use opcua_pubsub::{BuiltinType, StatusCode, Variant};
use serde_json::Value as Json;

use crate::datatype::widen;

/// A CLASP value for a Variant. Time is RFC 3339 text, ids and names
/// their text, a matrix nested arrays; a structure's body is its bytes.
pub(super) fn from_variant(variant: &Variant) -> Value {
    match variant {
        Variant::Empty => Value::Null,
        Variant::Boolean(b) => Value::Bool(*b),
        Variant::SByte(n) => Value::Int(i64::from(*n)),
        Variant::Byte(n) => Value::Int(i64::from(*n)),
        Variant::Int16(n) => Value::Int(i64::from(*n)),
        Variant::UInt16(n) => Value::Int(i64::from(*n)),
        Variant::Int32(n) => Value::Int(i64::from(*n)),
        Variant::UInt32(n) => Value::Int(i64::from(*n)),
        Variant::Int64(n) => Value::Int(*n),
        Variant::UInt64(n) => i64::try_from(*n).map_or(Value::Float(*n as f64), Value::Int),
        Variant::Float(f) => Value::Float(widen(*f)),
        Variant::Double(f) => Value::Float(*f),
        Variant::String(s) | Variant::XmlElement(s) => Value::String(s.clone()),
        Variant::DateTime(t) => t.to_rfc3339().map_or(Value::Null, Value::String),
        Variant::Guid(g) => Value::String(g.to_string()),
        Variant::ByteString(b) => Value::Bytes(b.clone()),
        Variant::NodeId(id) => Value::String(id.to_string()),
        Variant::ExpandedNodeId(id) => Value::String(id.node.to_string()),
        Variant::StatusCode(s) => Value::String(s.to_string()),
        Variant::QualifiedName(q) => Value::String(q.name.clone()),
        Variant::LocalizedText(t) => t.text.clone().map_or(Value::Null, Value::String),
        Variant::ExtensionObject(o) => match &o.body {
            opcua_pubsub::ExtensionBody::None => Value::Null,
            opcua_pubsub::ExtensionBody::Binary(b) => Value::Bytes(b.clone()),
            opcua_pubsub::ExtensionBody::Xml(x) => Value::String(x.clone()),
        },
        Variant::DataValue(d) => from_variant(&d.value),
        Variant::Variant(v) => from_variant(v),
        Variant::DiagnosticInfo(_) => Value::Null,
        Variant::Array(a) => {
            let flat: Vec<Value> = a.values.iter().map(from_variant).collect();
            nest(flat, &a.dimensions)
        }
    }
}

/// A flat array as nested arrays of `dimensions` (the last varying
/// fastest), when they say more than one.
fn nest(flat: Vec<Value>, dimensions: &[u32]) -> Value {
    if dimensions.len() < 2 {
        return Value::Array(flat);
    }
    let inner: usize = dimensions[1..].iter().map(|d| *d as usize).product();
    if inner == 0 || flat.len() != inner * dimensions[0] as usize {
        return Value::Array(flat);
    }
    let mut rows = Vec::with_capacity(dimensions[0] as usize);
    let mut rest = flat.into_iter();
    for _ in 0..dimensions[0] {
        let row: Vec<Value> = rest.by_ref().take(inner).collect();
        rows.push(nest(row, &dimensions[1..]));
    }
    Value::Array(rows)
}

/// `json` as a CLASP value: whole numbers as integers, objects as maps.
pub(super) fn from_json(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => n
            .as_i64()
            .map_or_else(|| Value::Float(n.as_f64().unwrap_or(f64::NAN)), Value::Int),
        Json::String(s) => Value::String(s.clone()),
        Json::Array(items) => Value::Array(items.iter().map(from_json).collect()),
        Json::Object(map) => {
            Value::Map(map.iter().map(|(k, v)| (k.clone(), from_json(v))).collect())
        }
    }
}

/// The CLASP datatype of a field of `builtin` type and `value_rank`.
pub(super) fn datatype(builtin: u8, value_rank: i32) -> Option<&'static str> {
    if value_rank >= 1 {
        return Some("array");
    }
    let ty = BuiltinType::from_id(builtin)?;
    Some(match ty {
        BuiltinType::Boolean => "bool",
        BuiltinType::SByte
        | BuiltinType::Byte
        | BuiltinType::Int16
        | BuiltinType::UInt16
        | BuiltinType::Int32
        | BuiltinType::UInt32
        | BuiltinType::Int64 => "i64",
        BuiltinType::UInt64 | BuiltinType::Float | BuiltinType::Double => "f64",
        BuiltinType::ByteString => "bytes",
        BuiltinType::ExtensionObject => return None,
        _ => "string",
    })
}

/// The datatype a value shows, when nothing else says.
pub(super) fn datatype_of(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "bool",
        Value::Int(_) => "i64",
        Value::Float(_) => "f64",
        Value::String(_) | Value::Null => "string",
        Value::Bytes(_) => "bytes",
        Value::Array(_) => "array",
        Value::Map(_) => "map",
    }
}

/// What a status that is not good says, by its name.
pub(super) fn quality(status: StatusCode) -> String {
    match status.name() {
        Some(name) => name.to_string(),
        None if status.is_bad() => format!("Bad (0x{:08X})", status.0),
        None => format!("Uncertain (0x{:08X})", status.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opcua_pubsub::{Array, DateTime, LocalizedText};

    #[test]
    fn variants_become_clasp_values() {
        assert_eq!(
            from_variant(&Variant::UInt64(u64::MAX)),
            Value::Float(u64::MAX as f64)
        );
        assert_eq!(from_variant(&Variant::Float(0.1)), Value::Float(0.1));
        assert_eq!(
            from_variant(&Variant::DateTime(DateTime::from_unix_micros(
                1_766_916_930_250_000
            ))),
            Value::String("2025-12-28T10:15:30.25Z".into())
        );
        assert_eq!(
            from_variant(&Variant::LocalizedText(LocalizedText::new("on"))),
            Value::String("on".into())
        );
        let matrix = Variant::Array(Array {
            element: BuiltinType::Int32,
            values: (1..=6).map(Variant::Int32).collect(),
            dimensions: vec![2, 3],
        });
        assert_eq!(
            from_variant(&matrix),
            Value::Array(vec![
                Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)]),
                Value::Array(vec![Value::Int(4), Value::Int(5), Value::Int(6)]),
            ])
        );
    }

    #[test]
    fn types_and_statuses() {
        assert_eq!(datatype(BuiltinType::Double.id(), -1), Some("f64"));
        assert_eq!(datatype(BuiltinType::UInt16.id(), 1), Some("array"));
        assert_eq!(datatype(0, -1), None);
        assert_eq!(quality(StatusCode(0x808C_0000)), "BadSensorFailure");
        assert_eq!(quality(StatusCode(0x8FFF_0000)), "Bad (0x8FFF0000)");
    }
}
