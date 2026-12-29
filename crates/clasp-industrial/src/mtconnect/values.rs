//! MTConnect observations as CLASP values, and what ANNOUNCE says of each
//! data item.

use clasp_core::Value;
use mtconnect::{Category, Condition, DataItem, Level};
use std::collections::HashMap;

/// Events whose values are counts or percentages, though events are text.
fn numeric_event(kind: &str) -> bool {
    matches!(kind, "PART_COUNT" | "LINE_NUMBER" | "LINE" | "BLOCK_COUNT")
        || kind.ends_with("_OVERRIDE")
}

/// A number from text: an integer when it is one.
fn number(text: &str) -> Option<Value> {
    if let Ok(i) = text.parse::<i64>() {
        return Some(Value::Int(i));
    }
    text.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .map(Value::Float)
}

/// The value of a sample or event; none when the agent does not know it.
pub fn value(item: &DataItem, observed: &mtconnect::Value) -> Option<Value> {
    use mtconnect::Value as M;
    Some(match observed {
        M::Unavailable => return None,
        M::Number(n) => Value::Float(*n),
        M::Numbers(list) => Value::Array(list.iter().map(|n| Value::Float(*n)).collect()),
        M::Text(text) if numeric_event(&item.kind) => {
            number(text).unwrap_or_else(|| Value::String(text.clone()))
        }
        M::Text(text) => Value::String(text.clone()),
        M::Entries(entries) => Value::Map(
            entries
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        number(v).unwrap_or_else(|| Value::String(v.clone())),
                    )
                })
                .collect(),
        ),
        // Conditions are kept apart: see Conditions.
        M::Condition(_) => return None,
    })
}

/// The warnings and faults of one condition data item that are active.
#[derive(Default)]
pub struct Conditions {
    active: Vec<Condition>,
    /// Normal or unavailable when nothing is active.
    rest: Option<Level>,
}

impl Conditions {
    /// Take an observation: a warning or fault adds or replaces the one
    /// with its code; normal clears its code, or everything without one.
    pub fn take(&mut self, c: &Condition) {
        match c.level {
            Level::Warning | Level::Fault => {
                self.active.retain(|a| a.native_code != c.native_code);
                self.active.push(c.clone());
            }
            Level::Normal if c.native_code.is_some() => {
                self.active.retain(|a| a.native_code != c.native_code);
                self.rest = Some(Level::Normal);
            }
            level => {
                self.active.clear();
                self.rest = Some(level);
            }
        }
    }

    pub fn unavailable(&self) -> bool {
        self.active.is_empty() && self.rest == Some(Level::Unavailable)
    }

    /// The condition as one value: its worst level, that one's code and
    /// text, and how many are active.
    pub fn value(&self) -> Value {
        // The newest fault, else the newest warning: max_by_key keeps the
        // last of equals.
        let worst = self.active.iter().max_by_key(|c| c.level == Level::Fault);
        let level = worst.map_or(self.rest.unwrap_or(Level::Unavailable), |c| c.level);
        let text = |s: &Option<String>| s.clone().map_or(Value::Null, Value::String);
        Value::Map(HashMap::from([
            ("level".to_string(), Value::String(level.as_str().into())),
            (
                "code".to_string(),
                worst.map_or(Value::Null, |c| text(&c.native_code)),
            ),
            (
                "text".to_string(),
                worst.map_or(Value::Null, |c| text(&c.text)),
            ),
            ("active".to_string(), Value::Int(self.active.len() as i64)),
        ]))
    }
}

/// The type ANNOUNCE says.
pub fn datatype(item: &DataItem) -> &'static str {
    match (item.category, item.representation.as_str()) {
        (Category::Condition, _) | (_, "DATA_SET" | "TABLE") => "map",
        (_, "TIME_SERIES") => "array",
        (Category::Sample, _) if three_d(&item.kind) => "array",
        (Category::Sample, _) => "f64",
        (Category::Event, _) if numeric_event(&item.kind) => "i64",
        (Category::Event, _) => "string",
    }
}

fn three_d(kind: &str) -> bool {
    matches!(
        kind,
        "PATH_POSITION" | "ORIENTATION" | "ACCELERATION_3D" | "VELOCITY_3D" | "POSITION_CARTESIAN"
    )
}

/// MTConnect's units as people write them.
pub fn unit(units: &str) -> String {
    match units {
        "MILLIMETER" => "mm",
        "MILLIMETER/SECOND" => "mm/s",
        "MILLIMETER/SECOND^2" => "mm/s^2",
        "MILLIMETER_3D" => "mm",
        "DEGREE" => "deg",
        "DEGREE/SECOND" => "deg/s",
        "DEGREE/SECOND^2" => "deg/s^2",
        "DEGREE_3D" => "deg",
        "REVOLUTION/MINUTE" => "rpm",
        "CELSIUS" => "C",
        "PERCENT" => "%",
        "SECOND" => "s",
        "VOLT" | "VOLT_DC" | "VOLT_AC" => "V",
        "AMPERE" | "AMPERE_DC" | "AMPERE_AC" => "A",
        "WATT" => "W",
        "WATT_SECOND" => "J",
        "NEWTON" => "N",
        "NEWTON_METER" => "N*m",
        "PASCAL" => "Pa",
        "LITER" => "L",
        "LITER/SECOND" => "L/s",
        "KILOGRAM" => "kg",
        "HERTZ" => "Hz",
        "MICRO_RADIAN" => "urad",
        other => return other.to_ascii_lowercase(),
    }
    .to_string()
}

/// What ANNOUNCE says a data item is.
pub fn description(item: &DataItem) -> String {
    let category = match item.category {
        Category::Sample => "sample",
        Category::Event => "event",
        Category::Condition => "condition",
    };
    let mut out = format!("{category} {}", item.kind);
    if let Some(sub) = &item.sub_type {
        out.push_str(&format!(" ({sub})"));
    }
    if !item.path.is_empty() {
        out.push_str(&format!(" in {}", item.path.join("/")));
    }
    out.push_str(&format!(", id {}", item.id));
    out
}
