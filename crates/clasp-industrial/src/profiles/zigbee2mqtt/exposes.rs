//! A device's `exposes`, as Zigbee2MQTT lists them in
//! `bridge/devices`: what each property is, how its values read, and how a
//! write of it is sent.

use clasp_core::Value;
use serde_json::Value as Json;

use crate::profiles::json::{to_json, to_value};
use crate::profiles::Spec;

/// The `access` bits: published in the state, settable, gettable.
const PUBLISHED: u64 = 1;
const SETTABLE: u64 = 2;
pub const GETTABLE: u64 = 4;

/// What a property is.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Binary {
        on: Json,
        off: Json,
        toggle: Option<Json>,
    },
    Numeric {
        min: Option<f64>,
        max: Option<f64>,
        presets: Vec<String>,
    },
    Enum(Vec<String>),
    Text,
    /// A property with parts, such as `color` with `x` and `y`: one map.
    Composite,
    List,
}

/// One property of a device.
#[derive(Clone, Debug, PartialEq)]
pub struct Expose {
    pub property: String,
    pub kind: Kind,
    pub access: u64,
    pub unit: Option<String>,
    pub description: Option<String>,
}

/// Every property in `exposes`, a light's or a switch's features each one
/// of their own, a composite as one.
pub fn read(exposes: &Json) -> Vec<Expose> {
    let mut out = Vec::new();
    if let Some(list) = exposes.as_array() {
        for expose in list {
            walk(expose, &mut out);
        }
    }
    out
}

fn walk(expose: &Json, out: &mut Vec<Expose>) {
    let kind = expose.get("type").and_then(Json::as_str).unwrap_or("");
    if kind != "composite" {
        if let Some(features) = expose.get("features").and_then(Json::as_array) {
            for feature in features {
                walk(feature, out);
            }
            return;
        }
    }
    let Some(property) = expose.get("property").and_then(Json::as_str) else {
        return;
    };
    let mut access = expose
        .get("access")
        .and_then(Json::as_u64)
        .unwrap_or(PUBLISHED);
    let number = |key: &str| expose.get(key).and_then(Json::as_f64);
    let kind = match kind {
        "binary" => Kind::Binary {
            on: expose.get("value_on").cloned().unwrap_or(Json::Bool(true)),
            off: expose
                .get("value_off")
                .cloned()
                .unwrap_or(Json::Bool(false)),
            toggle: expose.get("value_toggle").cloned(),
        },
        "numeric" => Kind::Numeric {
            min: number("value_min"),
            max: number("value_max"),
            presets: expose
                .get("presets")
                .and_then(Json::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|p| p.get("name").and_then(Json::as_str))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        },
        "enum" => Kind::Enum(
            expose
                .get("values")
                .and_then(Json::as_array)
                .map(|list| {
                    list.iter()
                        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "composite" => {
            // Its parts say whether it is published and settable.
            for feature in expose
                .get("features")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
            {
                access |= feature.get("access").and_then(Json::as_u64).unwrap_or(0);
            }
            Kind::Composite
        }
        "list" => Kind::List,
        _ => Kind::Text,
    };
    // Two composites can share a property (`color` for xy and for hue).
    if let Some(seen) = out.iter_mut().find(|e| e.property == property) {
        seen.access |= access;
        return;
    }
    let label = expose.get("label").and_then(Json::as_str);
    let said = expose.get("description").and_then(Json::as_str).or(label);
    let description = match (&kind, said) {
        (Kind::Enum(values), said) if !values.is_empty() => Some(match said {
            Some(said) => format!("{said} ({})", values.join(", ")),
            None => values.join(", "),
        }),
        (_, said) => said.map(str::to_string),
    };
    out.push(Expose {
        property: property.to_string(),
        kind,
        access,
        unit: expose
            .get("unit")
            .and_then(Json::as_str)
            .map(str::to_string),
        description,
    });
}

impl Expose {
    /// The point it is.
    pub fn spec(&self) -> Spec {
        let datatype = match &self.kind {
            Kind::Binary { .. } => "bool",
            Kind::Numeric { .. } => "f64",
            Kind::Enum(_) | Kind::Text => "string",
            Kind::Composite => "map",
            Kind::List => "array",
        };
        let range = match &self.kind {
            Kind::Numeric {
                min: Some(min),
                max: Some(max),
                ..
            } => Some((*min, *max)),
            _ => None,
        };
        Spec {
            key: self.property.clone(),
            path: self.property.clone(),
            datatype,
            unit: self.unit.clone(),
            range,
            description: self.description.clone(),
            readable: self.access & PUBLISHED != 0,
            writable: self.access & SETTABLE != 0,
            event: is_event(&self.property),
        }
    }

    /// A value from the device's state, as the point holds it.
    pub fn value(&self, json: &Json) -> Result<Value, String> {
        match &self.kind {
            Kind::Binary { on, off, .. } => {
                if json == on {
                    Ok(Value::Bool(true))
                } else if json == off {
                    Ok(Value::Bool(false))
                } else if let Json::Bool(b) = json {
                    Ok(Value::Bool(*b))
                } else {
                    Err(format!("{json} is neither {on} nor {off}"))
                }
            }
            Kind::Numeric { .. } => match json.as_f64() {
                Some(n) => Ok(Value::Float(n)),
                // A preset's name, or text a converter sent.
                None => Ok(to_value(json)),
            },
            _ => Ok(to_value(json)),
        }
    }

    /// `value` as the device's `/set` takes it, or why it does not fit.
    pub fn encode(&self, value: &Value) -> Result<Json, String> {
        match &self.kind {
            Kind::Binary { on, off, toggle } => match value {
                Value::Bool(true) => Ok(on.clone()),
                Value::Bool(false) => Ok(off.clone()),
                Value::Int(1) => Ok(on.clone()),
                Value::Int(0) => Ok(off.clone()),
                Value::String(s) => {
                    for known in [Some(on), Some(off), toggle.as_ref()].into_iter().flatten() {
                        if known.as_str().is_some_and(|k| k.eq_ignore_ascii_case(s)) {
                            return Ok(known.clone());
                        }
                    }
                    Err(format!(
                        "{s:?} is not {}",
                        choices(on, off, toggle.as_ref())
                    ))
                }
                _ => Err(format!(
                    "a write must be true or false, or {}",
                    choices(on, off, toggle.as_ref())
                )),
            },
            Kind::Numeric { min, max, presets } => {
                if let Value::String(s) = value {
                    if presets.iter().any(|p| p == s) {
                        return Ok(Json::String(s.clone()));
                    }
                    return Err(if presets.is_empty() {
                        "a write must be a number".to_string()
                    } else {
                        format!("{s:?} is not a number or one of {}", presets.join(", "))
                    });
                }
                let Some(n) = value.as_f64().filter(|n| n.is_finite()) else {
                    return Err("a write must be a number".into());
                };
                if let Some(min) = min.filter(|min| n < *min) {
                    return Err(format!("{n} is below the least, {min}"));
                }
                if let Some(max) = max.filter(|max| n > *max) {
                    return Err(format!("{n} is above the most, {max}"));
                }
                // Whole numbers go as integers, which every converter takes.
                if n.fract() == 0.0 && n.abs() < 9.0e15 {
                    Ok(Json::from(n as i64))
                } else {
                    Ok(Json::from(n))
                }
            }
            Kind::Enum(values) => match value {
                Value::String(s) if values.is_empty() || values.contains(s) => {
                    Ok(Json::String(s.clone()))
                }
                Value::String(s) => Err(format!("{s:?} is not one of {}", values.join(", "))),
                _ => Err(format!("a write must be one of {}", values.join(", "))),
            },
            Kind::Text => match value {
                Value::String(s) => Ok(Json::String(s.clone())),
                _ => Err("a write must be text".into()),
            },
            Kind::Composite => match value {
                Value::Map(_) => Ok(to_json(value)),
                _ => Err(
                    "a write must be a map of its parts, such as {\"x\": 0.3, \"y\": 0.3}".into(),
                ),
            },
            Kind::List => match value {
                Value::Array(_) => Ok(to_json(value)),
                _ => Err("a write must be a list".into()),
            },
        }
    }
}

fn choices(on: &Json, off: &Json, toggle: Option<&Json>) -> String {
    match toggle {
        Some(t) => format!("{on}, {off} or {t}"),
        None => format!("{on} or {off}"),
    }
}

/// Whether a property is momentary: a button's `action`, sent once per
/// press and not kept in Zigbee2MQTT's state.
pub fn is_event(property: &str) -> bool {
    property == "action"
}
