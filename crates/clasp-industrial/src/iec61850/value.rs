//! MMS values to CLASP values and back, by the type the IED gives for
//! each, and a data object's quality to a reading.

use clasp_core::Value;
use iec61850_kit::client::{Component, TypeSpec};
use iec61850_kit::common::{Quality, Validity};
use iec61850_kit::proto::data::Value as Mms;
use std::collections::HashMap;

use crate::datatype::{int, number, truthy, widen};
use crate::driver::Reading;

/// The type below `spec` along `path` (sub objects and attributes, an
/// array element as `name(2)`), with the index of each step in the
/// structure's value: where a member's value holds the point's.
pub(super) fn descend<'a>(
    mut spec: &'a TypeSpec,
    path: &[String],
) -> Option<(&'a TypeSpec, Vec<usize>)> {
    let mut steps = Vec::new();
    for part in path {
        let (name, index) = iec61850_kit::common::split_index(part);
        let TypeSpec::Structure { components, .. } = spec else {
            return None;
        };
        let at = components
            .iter()
            .position(|c| c.name.as_deref() == Some(name))?;
        steps.push(at);
        spec = &components[at].type_spec;
        if let Some(i) = index {
            let TypeSpec::Array {
                elements,
                element_type,
                ..
            } = spec
            else {
                return None;
            };
            if i >= *elements {
                return None;
            }
            steps.push(i as usize);
            spec = element_type;
        }
    }
    Some((spec, steps))
}

/// The value at `steps` inside `value`.
pub(super) fn pick<'a>(mut value: &'a Mms, steps: &[usize]) -> Option<&'a Mms> {
    for &i in steps {
        value = match value {
            Mms::Structure(items) | Mms::Array(items) => items.get(i)?,
            _ => return None,
        };
    }
    Some(value)
}

/// Where the quality of the attribute at `path` under its data object
/// is: the `q` of the deepest structure on the way that has one, as a
/// path from the data object. None when there is none (a setting).
pub(super) fn quality_path(object: &TypeSpec, path: &[String]) -> Option<Vec<String>> {
    let has_q = |spec: &TypeSpec| match spec {
        TypeSpec::Structure { components, .. } => components.iter().any(|c| {
            c.name.as_deref() == Some("q") && matches!(c.type_spec, TypeSpec::BitString(_))
        }),
        _ => false,
    };
    let mut found = has_q(object).then(Vec::new);
    // `path` starts with the data object itself.
    for n in 1..path.len() {
        let (spec, _) = descend(object, &path[1..n])?;
        if has_q(spec) {
            found = Some(path[1..n].to_vec());
        }
    }
    found.map(|mut p| {
        p.push("q".into());
        p
    })
}

/// A CLASP value for an MMS one, its structures as maps when `spec` names
/// their parts. A time is RFC 3339 text, a bit string a whole number
/// (most significant bit first), so a double point is 0 to 3.
pub(super) fn from_mms(value: &Mms, spec: Option<&TypeSpec>) -> Result<Value, String> {
    Ok(match value {
        Mms::Boolean(b) => Value::Bool(*b),
        Mms::Integer(n) => Value::Int(*n),
        Mms::Unsigned(n) => match i64::try_from(*n) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Float(*n as f64),
        },
        Mms::Float32(f) => Value::Float(widen(*f)),
        Mms::Float64(f) => Value::Float(*f),
        Mms::VisibleString(s) | Mms::MmsString(s) => Value::String(s.clone()),
        Mms::OctetString(b) => Value::Bytes(b.clone()),
        Mms::BitString { unused, bytes } => Value::Int(bits(*unused, bytes)?),
        Mms::UtcTime(t) => {
            let shown = t.to_string();
            Value::String(shown.split(' ').next().unwrap_or_default().to_string())
        }
        Mms::BinaryTime(b) => Value::Bytes(b.clone()),
        Mms::Array(items) => {
            let element = match spec {
                Some(TypeSpec::Array { element_type, .. }) => Some(&**element_type),
                _ => None,
            };
            Value::Array(
                items
                    .iter()
                    .map(|v| from_mms(v, element))
                    .collect::<Result<_, _>>()?,
            )
        }
        Mms::Structure(items) => match spec {
            Some(TypeSpec::Structure { components, .. })
                if components.len() == items.len()
                    && components.iter().all(|c| c.name.is_some()) =>
            {
                let mut map = HashMap::new();
                for (c, v) in components.iter().zip(items) {
                    let name = c.name.clone().unwrap_or_default();
                    map.insert(name, from_mms(v, Some(&c.type_spec))?);
                }
                Value::Map(map)
            }
            _ => Value::Array(
                items
                    .iter()
                    .map(|v| from_mms(v, None))
                    .collect::<Result<_, _>>()?,
            ),
        },
        _ => return Err("a value of a kind MMS has and IEC 61850 does not use".into()),
    })
}

/// A bit string's bits as a number, the first bit the most significant.
fn bits(unused: u8, bytes: &[u8]) -> Result<i64, String> {
    if bytes.len() > 7 || unused > 7 {
        return Err("a bit string longer than 56 bits".into());
    }
    let mut n: i64 = 0;
    for b in bytes {
        n = (n << 8) | i64::from(*b);
    }
    Ok(n >> unused)
}

/// The MMS value of type `spec` for `value`, refusing one it cannot hold.
pub(super) fn to_mms(spec: &TypeSpec, value: &Value) -> Result<Mms, String> {
    Ok(match spec {
        TypeSpec::Boolean => Mms::Boolean(truthy(value)?),
        TypeSpec::Integer(width) => {
            let w = u32::from((*width).clamp(1, 64));
            let (low, high) = (-(1i128 << (w - 1)), (1i128 << (w - 1)) - 1);
            Mms::Integer(int(value, low, high)? as i64)
        }
        TypeSpec::Unsigned(width) => {
            let w = u32::from((*width).clamp(1, 64));
            Mms::Unsigned(int(value, 0, (1i128 << w) - 1)? as u64)
        }
        TypeSpec::FloatingPoint { format_width, .. } => {
            let f = number(value)?;
            if *format_width > 32 {
                Mms::Float64(f)
            } else {
                Mms::Float32(crate::datatype::float32(f)?)
            }
        }
        TypeSpec::VisibleString(most) | TypeSpec::MmsString(most) => {
            let Value::String(s) = value else {
                return Err("expects text".into());
            };
            let most = most.unsigned_abs() as usize;
            if most > 0 && s.len() > most {
                return Err(format!("expects at most {most} characters"));
            }
            if matches!(spec, TypeSpec::VisibleString(_)) {
                if !s.is_ascii() {
                    return Err("expects plain ASCII text".into());
                }
                Mms::VisibleString(s.clone())
            } else {
                Mms::MmsString(s.clone())
            }
        }
        TypeSpec::OctetString(most) => {
            let bytes = match value {
                Value::Bytes(b) => b.clone(),
                Value::String(s) => s.as_bytes().to_vec(),
                _ => return Err("expects bytes".into()),
            };
            let most = most.unsigned_abs() as usize;
            if most > 0 && bytes.len() > most {
                return Err(format!("expects at most {most} bytes"));
            }
            Mms::OctetString(bytes)
        }
        TypeSpec::BitString(length) => bit_string(length.unsigned_abs(), value)?,
        TypeSpec::Structure { components, .. } => structure(components, value)?,
        TypeSpec::Array {
            elements,
            element_type,
            ..
        } => {
            let Value::Array(items) = value else {
                return Err(format!("expects a list of {elements}"));
            };
            if items.len() != *elements as usize {
                return Err(format!("expects a list of {elements}"));
            }
            Mms::Array(
                items
                    .iter()
                    .map(|v| to_mms(element_type, v))
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => return Err("a value of this type is not written".into()),
    })
}

/// A bit string of `length` bits. A double point (two bits) also takes
/// true (on, 2), false (off, 1) and the names of its four states.
fn bit_string(length: u32, value: &Value) -> Result<Mms, String> {
    if length == 0 || length > 32 {
        return Err("a bit string of this length is not written".into());
    }
    let n = match (length, value) {
        (2, Value::Bool(on)) => {
            if *on {
                2
            } else {
                1
            }
        }
        (2, Value::String(s)) => match s.to_ascii_lowercase().as_str() {
            "intermediate" => 0,
            "off" | "open" => 1,
            "on" | "closed" => 2,
            "bad" | "bad-state" => 3,
            _ => return Err("expects on, off, intermediate or bad".into()),
        },
        (_, value) => int(value, 0, (1i128 << length) - 1)? as u32,
    };
    let unused = ((8 - length % 8) % 8) as u8;
    let bytes = length.div_ceil(8) as usize;
    let shifted = (u64::from(n) << unused).to_be_bytes();
    Ok(Mms::BitString {
        unused,
        bytes: shifted[8 - bytes..].to_vec(),
    })
}

/// A structure: from a map of its parts' names; an analogue value
/// (`f` or `i` alone) also from a number.
fn structure(components: &[Component], value: &Value) -> Result<Mms, String> {
    if let ([only], Some(_)) = (components, value.as_f64()) {
        if matches!(only.name.as_deref(), Some("f" | "i")) {
            return Ok(Mms::Structure(vec![to_mms(&only.type_spec, value)?]));
        }
    }
    let Value::Map(map) = value else {
        return Err("expects a map of its parts".into());
    };
    let mut out = Vec::with_capacity(components.len());
    for c in components {
        let name = c.name.as_deref().unwrap_or_default();
        let part = map
            .get(name)
            .ok_or_else(|| format!("expects its part {name}"))?;
        out.push(to_mms(&c.type_spec, part).map_err(|e| format!("{name}: {e}"))?);
    }
    if let Some(extra) = map
        .keys()
        .find(|k| !components.iter().any(|c| c.name.as_deref() == Some(k)))
    {
        return Err(format!("has no part {extra}"));
    }
    Ok(Mms::Structure(out))
}

/// A reading of `value` with the quality `q` of its data object.
pub(super) fn reading(value: Value, q: Option<Quality>) -> Reading {
    let Some(q) = q else {
        return Reading::Good(value);
    };
    let why = said(q);
    match q.validity {
        Validity::Good if why.is_empty() => Reading::Good(value),
        Validity::Good => Reading::Uncertain(value, why.join(", ")),
        Validity::Questionable | Validity::Reserved => {
            let mut all = vec!["questionable"];
            all.extend(why);
            Reading::Uncertain(value, all.join(", "))
        }
        Validity::Invalid => {
            let mut all = vec!["invalid"];
            all.extend(why);
            Reading::Bad(all.join(", "))
        }
    }
}

/// The quality's details that put a good value in doubt.
fn said(q: Quality) -> Vec<&'static str> {
    [
        (q.overflow, "overflow"),
        (q.out_of_range, "out of range"),
        (q.bad_reference, "bad reference"),
        (q.oscillatory, "oscillatory"),
        (q.failure, "failure"),
        (q.old_data, "old data"),
        (q.inconsistent, "inconsistent"),
        (q.inaccurate, "inaccurate"),
        (
            q.source == iec61850_kit::common::Source::Substituted,
            "substituted",
        ),
        (q.test, "test"),
        (q.operator_blocked, "operator blocked"),
    ]
    .into_iter()
    .filter_map(|(on, what)| on.then_some(what))
    .collect()
}

/// A quality from its MMS value.
pub(super) fn quality(value: &Mms) -> Option<Quality> {
    use iec61850_kit::proto::data::Typed;
    value.as_quality()
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
