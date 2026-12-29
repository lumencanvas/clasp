//! Sparkplug metric values as CLASP values, and back for commands.
//!
//! Integers become `Int` (a `UInt64` past `i64::MAX` a `Float`), `Float`
//! and `Double` become `Float`, a `DateTime` RFC 3339 text in UTC, as OPC
//! UA's do. Arrays become arrays, a `DataSet` a map of `columns` and
//! `rows`, a `Template` (an Ignition UDT) a map of its members.

use clasp_core::Value;
use srad_types::payload::data_set::data_set_value;
use srad_types::payload::{metric, DataSet, DataType, Metric};
use srad_types::{MetricValue, MetricValueKind};
use std::collections::HashMap;

/// The type announced for a metric of `datatype`.
pub fn announced(datatype: DataType) -> &'static str {
    use DataType::*;
    match datatype {
        Int8 | Int16 | Int32 | Int64 | UInt8 | UInt16 | UInt32 | UInt64 => "i64",
        Float | Double => "f64",
        Boolean => "bool",
        String | Text | Uuid | DateTime => "string",
        Bytes | File => "bytes",
        DataSet | Template | PropertySet | PropertySetList | Unknown => "map",
        _ => "array",
    }
}

fn unsigned(n: u64) -> Value {
    i64::try_from(n).map_or(Value::Float(n as f64), Value::Int)
}

/// `value` of `datatype` as a CLASP value; `None` for a null metric.
pub fn to_clasp(datatype: DataType, value: Option<MetricValue>) -> Result<Option<Value>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if datatype == DataType::Template {
        return match value.0 {
            metric::Value::TemplateValue(template) => Ok(Some(members(&template.metrics)?)),
            _ => Err("a Template metric without a template".into()),
        };
    }
    if datatype == DataType::DataSet {
        return match value.0 {
            metric::Value::DatasetValue(set) => Ok(Some(data_set(&set))),
            _ => Err("a DataSet metric without a data set".into()),
        };
    }
    let kind = MetricValueKind::try_from_metric_value(datatype, value)
        .map_err(|e| format!("a {datatype:?} that does not decode: {e}"))?;
    Ok(Some(from_kind(kind)))
}

fn from_kind(kind: MetricValueKind) -> Value {
    use MetricValueKind as K;
    let ints = |v: Vec<i64>| Value::Array(v.into_iter().map(Value::Int).collect());
    let floats = |v: Vec<f64>| Value::Array(v.into_iter().map(Value::Float).collect());
    match kind {
        K::Int8(n) => Value::Int(n.into()),
        K::Int16(n) => Value::Int(n.into()),
        K::Int32(n) => Value::Int(n.into()),
        K::Int64(n) => Value::Int(n),
        K::UInt8(n) => Value::Int(n.into()),
        K::UInt16(n) => Value::Int(n.into()),
        K::UInt32(n) => Value::Int(n.into()),
        K::UInt64(n) => unsigned(n),
        K::Float(n) => Value::Float(short(n)),
        K::Double(n) => Value::Float(n),
        K::Boolean(b) => Value::Bool(b),
        K::String(s) | K::Text(s) | K::Uuid(s) => Value::String(s),
        K::DateTime(t) => Value::String(rfc3339(t.date_time)),
        K::Bytes(b) | K::File(b) => Value::Bytes(b),
        K::Int8Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::Int16Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::Int32Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::Int64Array(v) => ints(v),
        K::UInt8Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::UInt16Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::UInt32Array(v) => ints(v.into_iter().map(i64::from).collect()),
        K::UInt64Array(v) => Value::Array(v.into_iter().map(unsigned).collect()),
        K::FloatArray(v) => floats(v.into_iter().map(short).collect()),
        K::DoubleArray(v) => floats(v),
        K::BooleanArray(v) => Value::Array(v.into_iter().map(Value::Bool).collect()),
        K::StringArray(v) => Value::Array(v.into_iter().map(Value::String).collect()),
        K::DateTimeArray(v) => Value::Array(
            v.into_iter()
                .map(|t| Value::String(rfc3339(t.date_time)))
                .collect(),
        ),
        // Read above, from the payload itself.
        K::DataSet(_) | K::Template(_) => Value::Null,
    }
}

/// An `f32` as the short decimal it was written as (0.1, not
/// 0.10000000149011612).
fn short(n: f32) -> f64 {
    n.to_string().parse().unwrap_or(n.into())
}

/// A template's members, by name, each as its own value.
fn members(metrics: &[Metric]) -> Result<Value, String> {
    let mut map = HashMap::new();
    for member in metrics {
        let Some(name) = &member.name else { continue };
        let datatype = member
            .datatype
            .and_then(|d| DataType::try_from(d as i32).ok())
            .unwrap_or(DataType::Unknown);
        let value = member.value.clone().map(MetricValue::from);
        let value = to_clasp(datatype, value)?.unwrap_or(Value::Null);
        map.insert(name.clone(), value);
    }
    Ok(Value::Map(map))
}

fn data_set(set: &DataSet) -> Value {
    let types: Vec<DataType> = set
        .types
        .iter()
        .map(|t| DataType::try_from(*t as i32).unwrap_or(DataType::Unknown))
        .collect();
    let rows = set
        .rows
        .iter()
        .map(|row| {
            let cells = row.elements.iter().enumerate().map(|(i, cell)| {
                let datatype = types.get(i).copied().unwrap_or(DataType::Unknown);
                cell.value
                    .as_ref()
                    .map_or(Value::Null, |v| cell_value(datatype, v))
            });
            Value::Array(cells.collect())
        })
        .collect();
    let columns = set.columns.iter().cloned().map(Value::String).collect();
    Value::Map(HashMap::from([
        ("columns".to_string(), Value::Array(columns)),
        ("rows".to_string(), Value::Array(rows)),
    ]))
}

fn cell_value(datatype: DataType, value: &data_set_value::Value) -> Value {
    use data_set_value::Value as V;
    match (datatype, value) {
        (DataType::Int8, V::IntValue(n)) => Value::Int((*n as i8).into()),
        (DataType::Int16, V::IntValue(n)) => Value::Int((*n as i16).into()),
        (DataType::Int32, V::IntValue(n)) => Value::Int((*n as i32).into()),
        (DataType::Int64, V::LongValue(n)) => Value::Int(*n as i64),
        (DataType::DateTime, V::LongValue(n)) => Value::String(rfc3339(*n)),
        (_, V::IntValue(n)) => Value::Int((*n).into()),
        (_, V::LongValue(n)) => unsigned(*n),
        (_, V::FloatValue(n)) => Value::Float(short(*n)),
        (_, V::DoubleValue(n)) => Value::Float(*n),
        (_, V::BooleanValue(b)) => Value::Bool(*b),
        (_, V::StringValue(s)) => Value::String(s.clone()),
        (_, V::ExtensionValue(_)) => Value::Null,
    }
}

/// Milliseconds since 1970 as RFC 3339 text in UTC.
pub fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        ms % 1000
    )
}

/// `value` as a metric of `datatype`, for a command. Refuses what does not
/// fit, saying why.
pub fn to_metric(datatype: DataType, value: &Value) -> Result<MetricValue, String> {
    let int = || -> Result<i64, String> {
        match value {
            Value::Int(n) => Ok(*n),
            Value::Float(f) if f.fract() == 0.0 && f.is_finite() => Ok(*f as i64),
            Value::Bool(b) => Ok(i64::from(*b)),
            _ => Err(format!("expects a whole number, not {}", kind_of(value))),
        }
    };
    let fits = |n: i64, low: i64, high: i64| {
        if n < low || n > high {
            Err(format!("expects a number from {low} to {high}"))
        } else {
            Ok(n)
        }
    };
    let float = || -> Result<f64, String> {
        match value {
            Value::Int(n) => Ok(*n as f64),
            Value::Float(f) => Ok(*f),
            _ => Err(format!("expects a number, not {}", kind_of(value))),
        }
    };
    Ok(match datatype {
        DataType::Int8 => MetricValue::from(fits(int()?, i8::MIN.into(), i8::MAX.into())? as i8),
        DataType::Int16 => {
            MetricValue::from(fits(int()?, i16::MIN.into(), i16::MAX.into())? as i16)
        }
        DataType::Int32 => {
            MetricValue::from(fits(int()?, i32::MIN.into(), i32::MAX.into())? as i32)
        }
        DataType::Int64 => MetricValue::from(int()?),
        DataType::UInt8 => MetricValue::from(fits(int()?, 0, u8::MAX.into())? as u8),
        DataType::UInt16 => MetricValue::from(fits(int()?, 0, u16::MAX.into())? as u16),
        DataType::UInt32 => MetricValue::from(fits(int()?, 0, u32::MAX.into())? as u32),
        DataType::UInt64 => MetricValue::from(fits(int()?, 0, i64::MAX)? as u64),
        DataType::Float => MetricValue::from(crate::datatype::float32(float()?)?),
        DataType::Double => {
            let f = float()?;
            if !f.is_finite() {
                return Err("expects a number, not NaN or infinity".into());
            }
            MetricValue::from(f)
        }
        DataType::Boolean => MetricValue::from(match value {
            Value::Bool(b) => *b,
            Value::Int(0) => false,
            Value::Int(1) => true,
            _ => return Err(format!("expects true or false, not {}", kind_of(value))),
        }),
        DataType::String | DataType::Text | DataType::Uuid => match value {
            Value::String(s) => MetricValue::from(s.clone()),
            _ => return Err(format!("expects text, not {}", kind_of(value))),
        },
        DataType::Bytes => match value {
            Value::Bytes(b) => MetricValue::from(b.clone()),
            _ => return Err(format!("expects bytes, not {}", kind_of(value))),
        },
        other => return Err(format!("is a {other:?}, which this gateway does not write")),
    })
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Int(_) => "a whole number",
        Value::Float(_) => "a number",
        Value::String(_) => "text",
        Value::Bytes(_) => "bytes",
        Value::Array(_) => "a list",
        Value::Map(_) => "a map",
    }
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
