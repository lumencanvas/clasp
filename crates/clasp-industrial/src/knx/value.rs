//! KNX datapoint bytes as CLASP values, and back, through knust's codecs.
//!
//! A value is what ETS shows: a switch a bool, a temperature in degrees,
//! a 5.001 brightness in percent, a string its text. A type with several
//! fields (a date and time, an RGB colour) is its text, as ETS writes it,
//! and takes the same text when written.

use clasp_core::Value;
use knust::protocol::dpt::DptType;

use crate::datatype::Kind;

/// The full scale of a type knust gives as its raw byte: 5.001 is 0 to
/// 100 percent, 5.003 0 to 360 degrees.
fn scaled(dpt: DptType) -> Option<f64> {
    match dpt.number_str().as_str() {
        "5.001" => Some(100.0),
        "5.003" => Some(360.0),
        _ => None,
    }
}

/// The integer families: a whole number decodes as an int.
fn integral(dpt: DptType) -> bool {
    matches!(dpt.main(), 5 | 6 | 7 | 8 | 12 | 13 | 17 | 20 | 29)
}

/// The kind the engine treats a point of `dpt` as, for ranges, scales and
/// deadbands; none for a type whose value is text.
pub fn kind(dpt: DptType) -> Option<Kind> {
    match dpt.main() {
        1 => Some(Kind::Bool),
        9 | 14 => Some(Kind::Float64),
        // 5.001 and 5.003 are scaled to percent and degrees.
        5 if scaled(dpt).is_some() => Some(Kind::Float64),
        5 | 7 | 12 | 17 | 20 => Some(Kind::Uint32),
        6 | 8 | 13 | 29 => Some(Kind::Int64),
        4 | 16 => Some(Kind::String(0)),
        _ => None,
    }
}

/// The unit ANNOUNCE says, from the datapoint type.
pub fn unit(dpt: DptType) -> Option<String> {
    let symbol = dpt.unit()?.symbol();
    Some(match symbol {
        "°C" => "C".to_string(),
        "°F" => "F".to_string(),
        "°" => "deg".to_string(),
        other => other.to_string(),
    })
}

/// The value of `payload` read as `dpt`.
pub fn decode(dpt: DptType, payload: &[u8]) -> Result<Value, String> {
    let view = dpt.decode_ref(payload).map_err(|e| e.to_string())?;
    if dpt.main() == 1 {
        return view
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| format!("{} gave no bool", dpt.number_str()));
    }
    if let Some(full) = scaled(dpt) {
        let raw = f64::from(payload[0]);
        // To a tenth, as the byte holds no finer.
        return Ok(Value::Float((raw * full / 255.0 * 10.0).round() / 10.0));
    }
    let text = view.formatted(dpt);
    if matches!(dpt.main(), 4 | 16) {
        return Ok(Value::String(text));
    }
    // The text is the engineering value with its unit, as ETS shows it.
    let number = match dpt.unit() {
        Some(unit) => text.strip_suffix(unit.symbol()).unwrap_or(&text).trim(),
        None => text.trim(),
    };
    if kind(dpt).is_some() {
        if integral(dpt) {
            if let Ok(n) = number.parse::<i64>() {
                return Ok(Value::Int(n));
            }
        }
        // The text is rounded for show: the number is the value itself.
        if let Some(n) = view.as_f64() {
            // A 2-byte float holds hundredths: no more digits than that.
            let n = if dpt.main() == 9 {
                (n * 100.0).round() / 100.0
            } else {
                n
            };
            return Ok(Value::Float(n));
        }
        if let Ok(n) = number.parse::<f64>() {
            return Ok(Value::Float(n));
        }
    }
    Ok(Value::String(text))
}

/// The bytes of `value` written as `dpt`.
pub fn encode(dpt: DptType, value: &Value) -> Result<Vec<u8>, String> {
    if let Some(full) = scaled(dpt) {
        let n = match value {
            Value::Int(i) => *i as f64,
            Value::Float(f) => *f,
            Value::String(s) => s
                .trim()
                .trim_end_matches(['%', '°'])
                .trim()
                .parse()
                .map_err(|_| format!("{} takes a number, not {s:?}", dpt.number_str()))?,
            other => {
                return Err(format!(
                    "{} takes a number, not {other:?}",
                    dpt.number_str()
                ))
            }
        };
        if !(0.0..=full).contains(&n) {
            return Err(format!("{} takes 0 to {full}, not {n}", dpt.number_str()));
        }
        return Ok(vec![(n * 255.0 / full).round() as u8]);
    }
    let text = match value {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) if integral(dpt) => {
            if f.fract() != 0.0 {
                return Err(format!(
                    "{} takes a whole number, not {f}",
                    dpt.number_str()
                ));
            }
            format!("{f:.0}")
        }
        Value::Float(f) => f.to_string(),
        Value::String(s) => s.clone(),
        other => {
            return Err(format!(
                "{} takes a number, a bool or its text, not {other:?}",
                dpt.number_str()
            ))
        }
    };
    dpt.parse(&text)
        .map_err(|e| format!("{text} as {}: {e}", dpt.number_str()))
}

/// Whether `dpt`'s value goes in the six bits of the APCI, as DPT 1 to 3
/// do, rather than in bytes after it.
pub fn compact(dpt: DptType) -> bool {
    dpt.main() <= 3
}
