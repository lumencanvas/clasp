//! OPC UA values to CLASP values and back, and status codes to readings.

use clasp_core::Value;
use ua::types::{DataValue, Identifier, NodeId, StatusCode, Variant};

use crate::datatype::{int, number, truthy, widen, Kind};
use crate::driver::Reading;

/// A status code's name, such as `BadNodeIdUnknown`.
pub(super) fn name(status: StatusCode) -> String {
    status.sub_code().name().to_string()
}

/// What a data change or read says about a point: its value with a good
/// or uncertain status, or why it has none.
pub(super) fn reading(data: &DataValue) -> Reading {
    let status = data.status();
    if status.is_bad() {
        return Reading::Bad(name(status));
    }
    let value = match &data.value {
        Some(variant) => from_variant(variant),
        None => Ok(Value::Null),
    };
    match value {
        Err(why) => Reading::Bad(why),
        Ok(value) if status.is_uncertain() => Reading::Uncertain(value, name(status)),
        Ok(value) => Reading::Good(value),
    }
}

/// A CLASP value for an OPC UA one. Time is RFC 3339 text; a structure is
/// not carried yet.
pub(super) fn from_variant(variant: &Variant) -> Result<Value, String> {
    Ok(match variant {
        Variant::Empty => Value::Null,
        Variant::Boolean(b) => Value::Bool(*b),
        Variant::SByte(n) => Value::Int(i64::from(*n)),
        Variant::Byte(n) => Value::Int(i64::from(*n)),
        Variant::Int16(n) => Value::Int(i64::from(*n)),
        Variant::UInt16(n) => Value::Int(i64::from(*n)),
        Variant::Int32(n) => Value::Int(i64::from(*n)),
        Variant::UInt32(n) => Value::Int(i64::from(*n)),
        Variant::Int64(n) => Value::Int(*n),
        Variant::UInt64(n) => match i64::try_from(*n) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Float(*n as f64),
        },
        Variant::Float(f) => Value::Float(widen(*f)),
        Variant::Double(f) => Value::Float(*f),
        Variant::String(text) => text.value().clone().map_or(Value::Null, Value::String),
        Variant::DateTime(time) => Value::String(time.as_chrono().to_rfc3339()),
        Variant::ByteString(bytes) => bytes.value.clone().map_or(Value::Null, Value::Bytes),
        Variant::LocalizedText(text) => {
            text.text.value().clone().map_or(Value::Null, Value::String)
        }
        Variant::QualifiedName(name) => {
            name.name.value().clone().map_or(Value::Null, Value::String)
        }
        Variant::Guid(guid) => Value::String(guid.to_string()),
        Variant::NodeId(id) => Value::String(id.to_string()),
        Variant::ExpandedNodeId(id) => Value::String(id.to_string()),
        Variant::StatusCode(status) => Value::String(name(*status)),
        Variant::Variant(inner) => from_variant(inner)?,
        Variant::Array(array) => Value::Array(
            array
                .values
                .iter()
                .map(from_variant)
                .collect::<Result<_, _>>()?,
        ),
        other => {
            let kind = other
                .scalar_type_id()
                .map_or_else(|| "structured".to_string(), |t| format!("{t:?}"));
            return Err(format!("a {kind} value is not carried yet"));
        }
    })
}

/// The built-in type a value's variant carries (1 Boolean to 12 String,
/// as OPC UA numbers them), to write the same type back.
pub(super) fn type_of(variant: &Variant) -> Option<u32> {
    variant.scalar_type_id().map(|t| t as u32)
}

/// The built-in type to write: the node's data type when it is a plain
/// one, else the type of the last value seen (a node typed `Number`, or an
/// enumeration of its own), else the point's `type`.
fn write_type(data_type: Option<&NodeId>, seen: Option<u32>, kind: Option<Kind>) -> Option<u32> {
    let declared = match data_type {
        Some(NodeId {
            namespace: 0,
            identifier: Identifier::Numeric(n),
        }) => match *n {
            n @ (1..=12 | 29) => Some(n),
            // Duration is a Double.
            290 => Some(11),
            _ => None,
        },
        _ => None,
    };
    declared.or(seen).or_else(|| {
        Some(match kind? {
            Kind::Bool => 1,
            Kind::Int8 => 2,
            Kind::Uint8 => 3,
            Kind::Int16 => 4,
            Kind::Uint16 => 5,
            Kind::Int32 => 6,
            Kind::Uint32 => 7,
            Kind::Int64 => 8,
            Kind::Uint64 => 9,
            Kind::Float32 => 10,
            Kind::Float64 => 11,
            Kind::String(_) => 12,
            Kind::Bcd16 | Kind::Bcd32 => return None,
        })
    })
}

/// The OPC UA value to write for `raw` to a node of `data_type` (read
/// from the server when it connected), whose last value was of type
/// `seen`, for a point of `kind` (see [`write_type`]). Refuses a value that
/// does not fit, saying why.
pub(super) fn to_variant(
    raw: &Value,
    data_type: Option<&NodeId>,
    seen: Option<u32>,
    kind: Option<Kind>,
) -> Result<Variant, String> {
    let Some(id) = write_type(data_type, seen, kind) else {
        return Err(match data_type {
            Some(t) => format!("writes of a node of data type {t} are not supported"),
            None => "the node's data type is not known yet".into(),
        });
    };
    let whole = |min: i128, max: i128| int(raw, min, max);
    Ok(match id {
        1 => Variant::Boolean(truthy(raw)?),
        2 => Variant::SByte(whole(i8::MIN.into(), i8::MAX.into())? as i8),
        3 => Variant::Byte(whole(0, u8::MAX.into())? as u8),
        4 => Variant::Int16(whole(i16::MIN.into(), i16::MAX.into())? as i16),
        5 => Variant::UInt16(whole(0, u16::MAX.into())? as u16),
        // Int32, and Enumeration (i=29), whose values are Int32.
        6 | 29 => Variant::Int32(whole(i32::MIN.into(), i32::MAX.into())? as i32),
        7 => Variant::UInt32(whole(0, u32::MAX.into())? as u32),
        8 => Variant::Int64(whole(i64::MIN.into(), i64::MAX.into())? as i64),
        9 => Variant::UInt64(whole(0, u64::MAX.into())? as u64),
        10 => {
            let n = number(raw)?;
            if n.abs() > f64::from(f32::MAX) {
                return Err("expects a number a float32 holds".into());
            }
            Variant::Float(n as f32)
        }
        11 => Variant::Double(number(raw)?),
        12 => match raw {
            Value::String(text) => Variant::String(text.as_str().into()),
            _ => return Err("expects text".into()),
        },
        other => {
            return Err(format!(
                "writes of a node of data type i={other} are not supported"
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_become_clasp_values() {
        assert_eq!(from_variant(&Variant::UInt16(7)), Ok(Value::Int(7)));
        assert_eq!(from_variant(&Variant::Float(22.1)), Ok(Value::Float(22.1)));
        assert_eq!(
            from_variant(&Variant::UInt64(u64::MAX)),
            Ok(Value::Float(u64::MAX as f64))
        );
        assert_eq!(
            from_variant(&Variant::String("run".into())),
            Ok(Value::String("run".into()))
        );
        assert_eq!(from_variant(&Variant::Empty), Ok(Value::Null));
    }

    #[test]
    fn a_write_takes_the_node_type_and_its_range() {
        let uint16 = NodeId::new(0, 5u32);
        assert_eq!(
            to_variant(&Value::Float(24.0), Some(&uint16), None, None),
            Ok(Variant::UInt16(24))
        );
        assert!(to_variant(&Value::Int(70_000), Some(&uint16), None, None)
            .unwrap_err()
            .contains("0 to 65535"));
        assert_eq!(
            to_variant(&Value::Int(1), None, None, Some(Kind::Bool)),
            Ok(Variant::Boolean(true))
        );
        // An enumeration of the server's own takes the type last seen.
        let custom = NodeId::new(2, "MyEnum");
        assert_eq!(
            to_variant(&Value::Int(2), Some(&custom), Some(6), None),
            Ok(Variant::Int32(2))
        );
        assert!(to_variant(&Value::Int(1), Some(&custom), None, None).is_err());
        assert!(to_variant(&Value::Int(1), None, None, None)
            .unwrap_err()
            .contains("not known"));
        assert!(to_variant(&Value::Float(1e39), None, Some(10), None).is_err());
    }

    #[test]
    fn a_status_decides_the_reading() {
        let mut data = DataValue::new_now(Variant::Double(1.5));
        assert_eq!(reading(&data), Reading::Good(Value::Float(1.5)));
        data.status = Some(StatusCode::UncertainLastUsableValue);
        assert_eq!(
            reading(&data),
            Reading::Uncertain(Value::Float(1.5), "UncertainLastUsableValue".into())
        );
        data.status = Some(StatusCode::BadNodeIdUnknown);
        assert_eq!(reading(&data), Reading::Bad("BadNodeIdUnknown".into()));
    }
}
