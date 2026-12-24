//! A timeline as a CLASP value, the form it takes on the wire. The value of
//! a Timeline PUBLISH is a map:
//!
//! ```text
//! {
//!   keyframes: [{time, value, easing?, bezier?}, ...],
//!   loop?: bool,
//!   start_time?: int,   // router clock, microseconds
//!   duration?: int,     // microseconds
//! }
//! ```
//!
//! `time` is microseconds from the start, `easing` one of the names of
//! [`EasingType`] (`linear` when absent), `bezier` four numbers.

use std::collections::HashMap;

use super::{EasingType, TimelineData, TimelineKeyframe, Value};

impl EasingType {
    /// The name the wire uses for this easing.
    pub fn name(self) -> &'static str {
        match self {
            EasingType::Linear => "linear",
            EasingType::EaseIn => "ease-in",
            EasingType::EaseOut => "ease-out",
            EasingType::EaseInOut => "ease-in-out",
            EasingType::Step => "step",
            EasingType::CubicBezier => "cubic-bezier",
        }
    }

    /// The easing with this wire name.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "linear" => EasingType::Linear,
            "ease-in" => EasingType::EaseIn,
            "ease-out" => EasingType::EaseOut,
            "ease-in-out" => EasingType::EaseInOut,
            "step" => EasingType::Step,
            "cubic-bezier" => EasingType::CubicBezier,
            _ => return None,
        })
    }
}

impl TimelineData {
    /// This timeline as the map a Timeline PUBLISH carries.
    pub fn to_value(&self) -> Value {
        let keyframes = self.keyframes.iter().map(keyframe_value).collect();
        let mut map = HashMap::from([
            ("keyframes".to_string(), Value::Array(keyframes)),
            ("loop".to_string(), Value::Bool(self.loop_)),
        ]);
        if let Some(start) = self.start_time {
            map.insert("start_time".to_string(), micros(start));
        }
        if let Some(duration) = self.duration {
            map.insert("duration".to_string(), micros(duration));
        }
        Value::Map(map)
    }

    /// The timeline a Timeline PUBLISH's value describes, or `None` if it is
    /// not one (not a map, no `keyframes`, a keyframe without `time` and
    /// `value`, an unknown easing).
    pub fn from_value(value: &Value) -> Option<Self> {
        let Value::Map(map) = value else {
            return None;
        };
        let Value::Array(keyframes) = map.get("keyframes")? else {
            return None;
        };
        let keyframes = keyframes
            .iter()
            .map(keyframe_from)
            .collect::<Option<Vec<_>>>()?;
        let loop_ = match map.get("loop") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return None,
        };
        Some(Self {
            keyframes,
            loop_,
            start_time: optional_micros(map.get("start_time"))?,
            duration: optional_micros(map.get("duration"))?,
        })
    }
}

fn keyframe_value(keyframe: &TimelineKeyframe) -> Value {
    let mut map = HashMap::from([
        ("time".to_string(), micros(keyframe.time)),
        ("value".to_string(), keyframe.value.clone()),
        (
            "easing".to_string(),
            Value::String(keyframe.easing.name().to_string()),
        ),
    ]);
    if let Some(bezier) = keyframe.bezier {
        let points = bezier.iter().map(|p| Value::Float(*p)).collect();
        map.insert("bezier".to_string(), Value::Array(points));
    }
    Value::Map(map)
}

fn keyframe_from(value: &Value) -> Option<TimelineKeyframe> {
    let Value::Map(map) = value else {
        return None;
    };
    let easing = match map.get("easing") {
        None | Some(Value::Null) => EasingType::default(),
        Some(Value::String(name)) => EasingType::from_name(name)?,
        Some(_) => return None,
    };
    let bezier = match map.get("bezier") {
        None | Some(Value::Null) => None,
        Some(Value::Array(points)) if points.len() == 4 => {
            let mut out = [0.0; 4];
            for (slot, point) in out.iter_mut().zip(points) {
                *slot = point.as_f64()?;
            }
            Some(out)
        }
        Some(_) => return None,
    };
    Some(TimelineKeyframe {
        time: to_micros(map.get("time")?)?,
        value: map.get("value")?.clone(),
        easing,
        bezier,
    })
}

fn micros(us: u64) -> Value {
    Value::Int(i64::try_from(us).unwrap_or(i64::MAX))
}

/// Microseconds from an int, or from a whole float (the JavaScript client
/// sends every number as one).
fn to_micros(value: &Value) -> Option<u64> {
    match value {
        Value::Int(n) => u64::try_from(*n).ok(),
        Value::Float(f) if f.is_finite() && *f >= 0.0 && f.fract() == 0.0 => Some(*f as u64),
        _ => None,
    }
}

/// `Some(None)` when absent, `None` when present but not microseconds.
fn optional_micros(value: Option<&Value>) -> Option<Option<u64>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(v) => to_micros(v).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyframe(time: u64, value: Value, easing: EasingType) -> TimelineKeyframe {
        TimelineKeyframe {
            time,
            value,
            easing,
            bezier: None,
        }
    }

    #[test]
    fn a_timeline_survives_the_value_form() {
        let mut curve = keyframe(500_000, Value::Float(0.5), EasingType::CubicBezier);
        curve.bezier = Some([0.25, 0.1, 0.25, 1.0]);
        let timeline = TimelineData {
            keyframes: vec![
                keyframe(0, Value::Float(0.0), EasingType::Linear),
                curve,
                keyframe(
                    1_000_000,
                    Value::Array(vec![Value::Int(255), Value::Int(0)]),
                    EasingType::Step,
                ),
            ],
            loop_: true,
            start_time: Some(1_797_000_000_000_000),
            duration: Some(2_000_000),
        };
        assert_eq!(
            TimelineData::from_value(&timeline.to_value()),
            Some(timeline)
        );
    }

    #[test]
    fn the_minimal_form_takes_defaults() {
        let value = Value::Map(HashMap::from([(
            "keyframes".to_string(),
            Value::Array(vec![Value::Map(HashMap::from([
                ("time".to_string(), Value::Float(1000.0)),
                ("value".to_string(), Value::Int(1)),
            ]))]),
        )]));
        let timeline = TimelineData::from_value(&value).unwrap();
        assert_eq!(
            timeline,
            TimelineData::new(vec![keyframe(1000, Value::Int(1), EasingType::Linear)])
        );
    }

    #[test]
    fn other_values_are_not_timelines() {
        let map = |entries: Vec<(&str, Value)>| {
            Value::Map(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            )
        };
        let frame = |entries: Vec<(&str, Value)>| {
            map(vec![("keyframes", Value::Array(vec![map(entries)]))])
        };
        for value in [
            Value::Float(1.0),
            map(vec![("value", Value::Int(1))]),
            frame(vec![("value", Value::Int(1))]),
            frame(vec![("time", Value::Int(-1)), ("value", Value::Int(1))]),
            frame(vec![("time", Value::Float(0.5)), ("value", Value::Int(1))]),
            frame(vec![
                ("time", Value::Int(0)),
                ("value", Value::Int(1)),
                ("easing", Value::String("bounce".into())),
            ]),
            frame(vec![
                ("time", Value::Int(0)),
                ("value", Value::Int(1)),
                ("bezier", Value::Array(vec![Value::Float(1.0)])),
            ]),
        ] {
            assert_eq!(TimelineData::from_value(&value), None, "{value:?}");
        }
    }

    #[test]
    fn every_easing_has_a_name_it_is_read_back_from() {
        for easing in [
            EasingType::Linear,
            EasingType::EaseIn,
            EasingType::EaseOut,
            EasingType::EaseInOut,
            EasingType::Step,
            EasingType::CubicBezier,
        ] {
            assert_eq!(EasingType::from_name(easing.name()), Some(easing));
            let json = serde_json::to_value(easing).unwrap();
            assert_eq!(json, serde_json::json!(easing.name()), "serde agrees");
        }
    }
}
