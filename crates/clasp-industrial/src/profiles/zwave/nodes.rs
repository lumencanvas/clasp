//! Z-Wave JS UI's nodes and their values, as its MQTT API's `getNodes`
//! gives them: what each value is, how it reads and how a write of it is
//! sent.

use clasp_core::Value;
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

use crate::profiles::json::{to_json, to_value};
use crate::profiles::{DeviceSpec, Spec};

/// A node.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: u64,
    pub name: String,
    pub loc: String,
    pub dead: bool,
    pub values: BTreeMap<String, Val>,
}

/// What a value holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Number,
    Bool,
    Text,
    Other,
}

/// A value of a node.
#[derive(Clone, Debug, PartialEq)]
pub struct Val {
    /// Its id, `<cc>-<endpoint>-<property>[-<key>]`.
    pub key: String,
    pub cc: u64,
    pub cc_name: String,
    pub endpoint: u64,
    pub property: String,
    property_json: Json,
    pub property_name: Option<String>,
    pub property_key: Option<String>,
    property_key_json: Option<Json>,
    property_key_name: Option<String>,
    kind: Kind,
    readable: bool,
    writeable: bool,
    stateless: bool,
    label: Option<String>,
    description: Option<String>,
    unit: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    /// A list value's choices: its value and the text Z-Wave JS shows.
    states: Vec<(Json, String)>,
    pub value: Option<Json>,
}

fn as_text(json: &Json) -> Option<String> {
    match json {
        Json::String(s) => Some(s.clone()),
        Json::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The nodes in a `getNodes` answer.
pub fn read_nodes(result: &Json) -> Vec<Node> {
    result
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(read_node)
        .collect()
}

fn read_node(node: &Json) -> Option<Node> {
    let id = node.get("id")?.as_u64()?;
    let text = |key: &str| {
        node.get(key)
            .and_then(Json::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let mut values = BTreeMap::new();
    let listed: Vec<&Json> = match node.get("values") {
        Some(Json::Object(map)) => map.values().collect(),
        Some(Json::Array(list)) => list.iter().collect(),
        _ => Vec::new(),
    };
    for value in listed {
        if let Some(val) = read_value(value) {
            values.insert(val.key.clone(), val);
        }
    }
    Some(Node {
        id,
        name: text("name"),
        loc: text("loc"),
        dead: node.get("status").and_then(Json::as_str) == Some("Dead"),
        values,
    })
}

/// A value as `getNodes`, or a gateway sending whole value ids, gives it.
pub fn read_value(value: &Json) -> Option<Val> {
    let cc = value.get("commandClass")?.as_u64()?;
    let property_json = value.get("property")?.clone();
    let property = as_text(&property_json)?;
    let endpoint = value.get("endpoint").and_then(Json::as_u64).unwrap_or(0);
    let property_key_json = value.get("propertyKey").filter(|k| !k.is_null()).cloned();
    let property_key = property_key_json.as_ref().and_then(as_text);
    let text = |key: &str| value.get(key).and_then(Json::as_str).map(str::to_string);
    let flag = |key: &str| value.get(key).and_then(Json::as_bool).unwrap_or(false);
    let key = text("id").unwrap_or_else(|| match &property_key {
        Some(k) => format!("{cc}-{endpoint}-{property}-{k}"),
        None => format!("{cc}-{endpoint}-{property}"),
    });
    let kind = match value.get("type").and_then(Json::as_str) {
        Some("number") => Kind::Number,
        Some("boolean") => Kind::Bool,
        Some("string") => Kind::Text,
        _ => Kind::Other,
    };
    let states = value
        .get("states")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s.get("value")?.clone(),
                s.get("text")?.as_str()?.to_string(),
            ))
        })
        .collect();
    Some(Val {
        key,
        cc,
        cc_name: text("commandClassName").unwrap_or_else(|| format!("CC {cc}")),
        endpoint,
        property,
        property_json,
        property_name: text("propertyName"),
        property_key,
        property_key_json,
        property_key_name: text("propertyKeyName"),
        kind,
        readable: value
            .get("readable")
            .and_then(Json::as_bool)
            .unwrap_or(true),
        writeable: flag("writeable"),
        stateless: flag("stateless"),
        label: text("label"),
        description: text("description"),
        unit: text("unit").filter(|u| !u.is_empty()),
        min: value.get("min").and_then(Json::as_f64),
        max: value.get("max").and_then(Json::as_f64),
        states,
        value: value.get("value").filter(|v| !v.is_null()).cloned(),
    })
}

impl Node {
    /// The device it is: `[<loc>/]<name>`, `nodeID_<id>` when unnamed.
    pub fn spec(&self) -> DeviceSpec {
        let name = if self.name.is_empty() {
            format!("nodeID_{}", self.id)
        } else {
            self.name.clone()
        };
        DeviceSpec {
            key: self.id.to_string(),
            name: if self.loc.is_empty() {
                name
            } else {
                format!("{}/{name}", self.loc)
            },
            points: self.values.values().map(Val::spec).collect(),
        }
    }
}

impl Val {
    /// The point it is, under its node: `<class>/[endpoint_<n>/]<property>[/<key>]`.
    pub fn spec(&self) -> Spec {
        let mut path = vec![self.cc_name.clone()];
        if self.endpoint > 0 {
            path.push(format!("endpoint_{}", self.endpoint));
        }
        path.push(
            self.property_name
                .clone()
                .unwrap_or_else(|| self.property.clone()),
        );
        if let Some(key) = self
            .property_key_name
            .as_ref()
            .or(self.property_key.as_ref())
        {
            path.push(key.clone());
        }
        let datatype = match (&self.kind, self.states.is_empty()) {
            (Kind::Number, false) => "i64",
            (Kind::Number, true) => "f64",
            (Kind::Bool, _) => "bool",
            (Kind::Text, _) => "string",
            (Kind::Other, _) => self
                .value
                .as_ref()
                .map_or("map", |v| crate::profiles::datatype_of(&to_value(v))),
        };
        let mut about: Vec<String> = [&self.label, &self.description]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        if !self.states.is_empty() {
            let choices: Vec<String> = self
                .states
                .iter()
                .map(|(v, t)| format!("{v} {t}"))
                .collect();
            about.push(format!("({})", choices.join(", ")));
        }
        Spec {
            key: self.key.clone(),
            path: path.join("/"),
            datatype,
            unit: self.unit.clone(),
            range: self.min.zip(self.max),
            description: (!about.is_empty()).then(|| about.join(" ")),
            readable: self.readable,
            writable: self.writeable,
            event: self.stateless,
        }
    }

    /// A value from the gateway, as the point holds it.
    pub fn read(&self, json: &Json) -> Value {
        match (&self.kind, json.as_f64()) {
            (Kind::Number, Some(n)) if !self.states.is_empty() && n.fract() == 0.0 => {
                Value::Int(n as i64)
            }
            (Kind::Number, Some(n)) => Value::Float(n),
            _ => to_value(json),
        }
    }

    /// The value id a write names.
    pub fn id(&self, node: u64) -> Json {
        let mut id = json!({
            "nodeId": node,
            "commandClass": self.cc,
            "endpoint": self.endpoint,
            "property": self.property_json,
        });
        if let Some(key) = &self.property_key_json {
            id["propertyKey"] = key.clone();
        }
        id
    }

    /// `value` as the value takes it, or why it does not fit.
    pub fn encode(&self, value: &Value) -> Result<Json, String> {
        match &self.kind {
            Kind::Number => {
                if let Value::String(s) = value {
                    return self
                        .states
                        .iter()
                        .find(|(_, t)| t.eq_ignore_ascii_case(s))
                        .map(|(v, _)| v.clone())
                        .ok_or_else(|| format!("{s:?} is not a number or one of its choices"));
                }
                let n = match value {
                    Value::Bool(b) => f64::from(u8::from(*b)),
                    other => other
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or("a write must be a number")?,
                };
                if let Some(min) = self.min.filter(|min| n < *min) {
                    return Err(format!("{n} is below the least, {min}"));
                }
                if let Some(max) = self.max.filter(|max| n > *max) {
                    return Err(format!("{n} is above the most, {max}"));
                }
                if n.fract() == 0.0 && n.abs() < 9.0e15 {
                    Ok(Json::from(n as i64))
                } else {
                    Ok(Json::from(n))
                }
            }
            Kind::Bool => match value {
                Value::Bool(b) => Ok(Json::Bool(*b)),
                Value::Int(0) => Ok(Json::Bool(false)),
                Value::Int(1) => Ok(Json::Bool(true)),
                _ => Err("a write must be true or false".into()),
            },
            Kind::Text => match value {
                Value::String(s) => Ok(Json::String(s.clone())),
                _ => Err("a write must be text".into()),
            },
            Kind::Other => Ok(to_json(value)),
        }
    }
}
