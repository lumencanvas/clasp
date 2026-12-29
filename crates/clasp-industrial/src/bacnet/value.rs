//! BACnet values to CLASP values and back.

use bacnet_types::primitives::PropertyValue;
use clasp_core::Value;

use super::source::{family, Family, Source};
use crate::datatype::{int, number, truthy, widen, Kind};
use crate::driver::Reading;

/// What a property held. A binary object's present value (active or
/// inactive, an enumeration on the wire) is a bool.
pub(super) fn reading(value: &PropertyValue, source: &Source, kind: Option<Kind>) -> Reading {
    use PropertyValue as P;
    let binary = source.is_present_value() && family(source.object.object_type()) == Family::Binary;
    Reading::Good(match value {
        P::Null => Value::Null,
        P::Boolean(b) => Value::Bool(*b),
        P::Enumerated(n) if binary || kind == Some(Kind::Bool) => Value::Bool(*n != 0),
        P::Unsigned(n) => match i64::try_from(*n) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Float(*n as f64),
        },
        P::Enumerated(n) => Value::Int((*n).into()),
        P::Signed(n) => Value::Int((*n).into()),
        // A sensor with nothing to say often sends NaN.
        P::Real(f) if !f.is_finite() => return no_number(),
        P::Double(f) if !f.is_finite() => return no_number(),
        P::Real(f) => Value::Float(widen(*f)),
        P::Double(f) => Value::Float(*f),
        P::CharacterString(s) => Value::String(s.clone()),
        P::OctetString(bytes) => Value::Bytes(bytes.clone()),
        P::BitString { unused_bits, data } => Value::Array(
            bits(*unused_bits, data)
                .into_iter()
                .map(Value::Bool)
                .collect(),
        ),
        P::Date(d) => Value::String(format!("{d:?}")),
        P::Time(t) => Value::String(format!("{t:?}")),
        P::ObjectIdentifier(oid) => Value::String(
            Source {
                object: *oid,
                property: bacnet_types::enums::PropertyIdentifier::PRESENT_VALUE,
                index: None,
            }
            .to_string(),
        ),
        P::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match reading(item, source, kind) {
                    Reading::Good(v) => out.push(v),
                    other => return other,
                }
            }
            Value::Array(out)
        }
        P::ApplicationData(_) => {
            return Reading::Bad("a constructed value: name one of its parts".into())
        }
    })
}

fn no_number() -> Reading {
    Reading::Bad("the device sent no number (NaN or infinity)".into())
}

/// `raw` as a REAL, refused past the largest one.
fn real(raw: &Value) -> Result<f32, String> {
    let n = number(raw)?;
    if n.abs() > f64::from(f32::MAX) {
        return Err(format!("{n} is past the largest a REAL holds"));
    }
    Ok(n as f32)
}

/// A bit string's bits, first bit first.
pub(super) fn bits(unused: u8, data: &[u8]) -> Vec<bool> {
    let total = (data.len() * 8).saturating_sub(unused.into());
    (0..total)
        .map(|i| data[i / 8] & (0x80 >> (i % 8)) != 0)
        .collect()
}

/// Why a value whose Status_Flags are `flags` is not plainly good: a
/// fault makes it bad; out of service or overridden by hand makes it
/// uncertain. In alarm says nothing about the value.
pub(super) fn judged(reading: Reading, flags: &PropertyValue) -> Reading {
    let PropertyValue::BitString { unused_bits, data } = flags else {
        return reading;
    };
    let bits = bits(*unused_bits, data);
    let on = |i: usize| bits.get(i).copied().unwrap_or(false);
    match reading {
        Reading::Good(value) if on(1) => {
            let _ = value;
            Reading::Bad("the device reports a fault".into())
        }
        Reading::Good(value) if on(3) => Reading::Uncertain(value, "out of service".into()),
        Reading::Good(value) if on(2) => {
            Reading::Uncertain(value, "overridden at the device".into())
        }
        other => other,
    }
}

/// The BACnet value to write for `raw` to `source`, whose value was last
/// read as `seen`. A present value takes its object type's own: a real
/// for an analog object, active or inactive for a binary one, a state
/// number from 1 for a multi-state one. Null relinquishes the gateway's
/// priority. Anything else takes the type the property was read as.
pub(super) fn to_value(
    raw: &Value,
    source: &Source,
    kind: Option<Kind>,
    seen: Option<&PropertyValue>,
) -> Result<PropertyValue, String> {
    use PropertyValue as P;
    if matches!(raw, Value::Null) {
        return Ok(P::Null);
    }
    if source.is_present_value() {
        match family(source.object.object_type()) {
            Family::Analog => return Ok(P::Real(real(raw)?)),
            Family::Binary => return Ok(P::Enumerated(truthy(raw)?.into())),
            Family::MultiState => {
                let n = int(raw, 1, u32::MAX.into())?;
                return Ok(P::Unsigned(n as u64));
            }
            Family::Other => {}
        }
    }
    let wanted = match (seen, kind) {
        (Some(seen), _) => seen.clone(),
        (None, Some(Kind::Bool)) => P::Boolean(false),
        (None, Some(Kind::Float32)) => P::Real(0.0),
        (None, Some(Kind::Float64)) => P::Double(0.0),
        (None, Some(Kind::String(_))) => P::CharacterString(String::new()),
        (None, Some(Kind::Int8 | Kind::Int16 | Kind::Int32 | Kind::Int64)) => P::Signed(0),
        (None, Some(_)) => P::Unsigned(0),
        (None, None) => {
            return Err("its type is not known yet: read it first, or give the point a type".into())
        }
    };
    Ok(match wanted {
        P::Boolean(_) => P::Boolean(truthy(raw)?),
        P::Real(_) => P::Real(real(raw)?),
        P::Double(_) => P::Double(number(raw)?),
        P::Unsigned(_) => P::Unsigned(int(raw, 0, u64::MAX.into())? as u64),
        P::Signed(_) => P::Signed(int(raw, i32::MIN.into(), i32::MAX.into())? as i32),
        P::Enumerated(_) => P::Enumerated(int(raw, 0, u32::MAX.into())? as u32),
        P::CharacterString(_) => match raw {
            Value::String(s) => P::CharacterString(s.clone()),
            other => return Err(format!("{other:?} is not text")),
        },
        other => {
            return Err(format!(
                "a {} cannot be written from here",
                type_name(&other)
            ))
        }
    })
}

/// The device's name for a value's type, as browsing shows it.
pub(super) fn type_name(value: &PropertyValue) -> &'static str {
    use PropertyValue as P;
    match value {
        P::Null => "Null",
        P::Boolean(_) => "Boolean",
        P::Unsigned(_) => "Unsigned",
        P::Signed(_) => "Signed",
        P::Real(_) => "Real",
        P::Double(_) => "Double",
        P::OctetString(_) => "OctetString",
        P::CharacterString(_) => "CharacterString",
        P::BitString { .. } => "BitString",
        P::Enumerated(_) => "Enumerated",
        P::Date(_) => "Date",
        P::Time(_) => "Time",
        P::ObjectIdentifier(_) => "ObjectIdentifier",
        P::List(_) => "List",
        P::ApplicationData(_) => "Constructed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(text: &str) -> Source {
        Source::parse(text).unwrap()
    }

    #[test]
    fn readings_by_object_type() {
        let r = |v: PropertyValue, s: &str| reading(&v, &src(s), src(s).kind());
        assert_eq!(
            r(PropertyValue::Real(21.5), "AV1"),
            Reading::Good(Value::Float(21.5))
        );
        assert_eq!(
            r(PropertyValue::Enumerated(1), "BI1"),
            Reading::Good(Value::Bool(true))
        );
        assert_eq!(
            r(PropertyValue::Enumerated(62), "AI1.units"),
            Reading::Good(Value::Int(62))
        );
        assert_eq!(
            r(PropertyValue::Unsigned(3), "MV1"),
            Reading::Good(Value::Int(3))
        );
        assert_eq!(
            r(
                PropertyValue::BitString {
                    unused_bits: 4,
                    data: vec![0b0100_0000]
                },
                "AV1.status-flags"
            ),
            Reading::Good(Value::Array(vec![
                Value::Bool(false),
                Value::Bool(true),
                Value::Bool(false),
                Value::Bool(false)
            ]))
        );
    }

    #[test]
    fn no_number_is_bad_and_none_is_written() {
        let r = |v: PropertyValue| reading(&v, &src("AV1"), src("AV1").kind());
        assert!(matches!(r(PropertyValue::Real(f32::NAN)), Reading::Bad(_)));
        assert!(matches!(
            r(PropertyValue::Double(f64::INFINITY)),
            Reading::Bad(_)
        ));
        let w = |v: Value, s: &str| to_value(&v, &src(s), src(s).kind(), None);
        // NaN would switch an output on.
        assert!(w(Value::Float(f64::NAN), "BO1").is_err());
        assert!(w(Value::Float(f64::NAN), "AV1").is_err());
        // Past the largest REAL would be written as infinity.
        assert!(w(Value::Float(1e39), "AV1")
            .unwrap_err()
            .contains("largest"));
        assert_eq!(
            w(Value::Float(-3.0e38), "AV1"),
            Ok(PropertyValue::Real(-3.0e38))
        );
    }

    #[test]
    fn status_flags_judge_a_value() {
        let flags = |b: u8| PropertyValue::BitString {
            unused_bits: 4,
            data: vec![b],
        };
        let good = || Reading::Good(Value::Float(1.0));
        assert_eq!(judged(good(), &flags(0)), good());
        assert_eq!(judged(good(), &flags(0x80)), good(), "in alarm");
        assert!(matches!(judged(good(), &flags(0x40)), Reading::Bad(_)));
        assert!(
            matches!(judged(good(), &flags(0x20)), Reading::Uncertain(_, ref w) if w.contains("overridden"))
        );
        assert!(
            matches!(judged(good(), &flags(0x10)), Reading::Uncertain(_, ref w) if w == "out of service")
        );
    }

    #[test]
    fn writes_take_the_object_types_value() {
        let w = |v: Value, s: &str| to_value(&v, &src(s), src(s).kind(), None);
        assert_eq!(w(Value::Int(23), "AV1"), Ok(PropertyValue::Real(23.0)));
        assert_eq!(
            w(Value::Bool(true), "BO1"),
            Ok(PropertyValue::Enumerated(1))
        );
        assert_eq!(w(Value::Int(2), "MV1"), Ok(PropertyValue::Unsigned(2)));
        assert!(w(Value::Int(0), "MV1").is_err(), "states start at 1");
        assert_eq!(w(Value::Null, "AO1"), Ok(PropertyValue::Null));
        assert!(w(Value::Int(1), "schedule:1.out-of-service").is_err());
        let seen = PropertyValue::Boolean(false);
        assert_eq!(
            to_value(
                &Value::Int(1),
                &src("AV1.out-of-service"),
                None,
                Some(&seen)
            ),
            Ok(PropertyValue::Boolean(true))
        );
    }
}
