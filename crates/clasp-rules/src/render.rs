//! Write rules in the documented file format, the one
//! [`parse_rules_file`](crate::parse_rules_file) reads: `{"rules": [...]}`
//! with `"type"` tags, cooldowns in seconds and the transform's `factor`.
//! A program that edits rules (the console, say) saves them with this, so
//! the file stays one a person can read and edit by hand.

use serde_json::{json, Map, Value as Json};

use crate::rule::{CompareOp, Rule, RuleAction, Transform, Trigger};

/// The rules as a rules file, pretty printed.
pub fn render_rules_file(rules: &[Rule]) -> String {
    let items: Vec<Json> = rules.iter().map(rule).collect();
    let mut text =
        serde_json::to_string_pretty(&json!({ "rules": items })).expect("rules render as JSON");
    text.push('\n');
    text
}

/// One rule as the file spells it.
pub fn render_rule(rule: &Rule) -> Json {
    self::rule(rule)
}

fn rule(r: &Rule) -> Json {
    let mut out = Map::new();
    out.insert("id".into(), json!(r.id));
    if r.name != r.id {
        out.insert("name".into(), json!(r.name));
    }
    if !r.enabled {
        out.insert("enabled".into(), json!(false));
    }
    out.insert("trigger".into(), trigger(&r.trigger));
    if !r.conditions.is_empty() {
        let conditions: Vec<Json> = r
            .conditions
            .iter()
            .map(|c| json!({ "address": c.address, "op": op(c.op), "value": value(&c.value) }))
            .collect();
        out.insert("conditions".into(), Json::Array(conditions));
    }
    out.insert(
        "actions".into(),
        Json::Array(r.actions.iter().map(action).collect()),
    );
    if let Some(cooldown) = r.cooldown {
        out.insert("cooldown".into(), json!(cooldown.as_secs_f64()));
    }
    Json::Object(out)
}

fn trigger(t: &Trigger) -> Json {
    match t {
        Trigger::OnChange { pattern } => json!({ "type": "on_change", "pattern": pattern }),
        Trigger::OnEvent { pattern } => json!({ "type": "on_event", "pattern": pattern }),
        Trigger::OnInterval { seconds } => json!({ "type": "on_interval", "seconds": seconds }),
        Trigger::OnThreshold {
            address,
            above,
            below,
        } => {
            let mut out = Map::new();
            out.insert("type".into(), json!("on_threshold"));
            out.insert("address".into(), json!(address));
            if let Some(above) = above {
                out.insert("above".into(), json!(above));
            }
            if let Some(below) = below {
                out.insert("below".into(), json!(below));
            }
            Json::Object(out)
        }
    }
}

fn op(op: CompareOp) -> &'static str {
    match op {
        CompareOp::Eq => "eq",
        CompareOp::Ne => "ne",
        CompareOp::Gt => "gt",
        CompareOp::Gte => "gte",
        CompareOp::Lt => "lt",
        CompareOp::Lte => "lte",
    }
}

fn value(v: &clasp_core::Value) -> Json {
    serde_json::to_value(v).unwrap_or(Json::Null)
}

fn action(a: &RuleAction) -> Json {
    match a {
        RuleAction::Set { address, value: v } => {
            json!({ "type": "set", "address": address, "value": value(v) })
        }
        RuleAction::Publish {
            address,
            signal,
            value: v,
        } => {
            let mut out = Map::new();
            out.insert("type".into(), json!("publish"));
            out.insert("address".into(), json!(address));
            if let Some(v) = v {
                out.insert("value".into(), value(v));
            }
            if *signal != clasp_core::SignalType::Event {
                out.insert(
                    "signal".into(),
                    serde_json::to_value(signal).unwrap_or(Json::Null),
                );
            }
            Json::Object(out)
        }
        RuleAction::SetFromTrigger { address, transform } => {
            let mut out = Map::new();
            out.insert("type".into(), json!("set_from_trigger"));
            out.insert("address".into(), json!(address));
            if !matches!(transform, Transform::Identity) {
                out.insert("transform".into(), self::transform(transform));
            }
            Json::Object(out)
        }
        RuleAction::Delay { milliseconds } => {
            json!({ "type": "delay", "milliseconds": milliseconds })
        }
    }
}

fn transform(t: &Transform) -> Json {
    match t {
        Transform::Identity => json!({ "type": "identity" }),
        Transform::Scale { scale, offset } => {
            json!({ "type": "scale", "factor": scale, "offset": offset })
        }
        Transform::Clamp { min, max } => json!({ "type": "clamp", "min": min, "max": max }),
        Transform::Threshold { value } => json!({ "type": "threshold", "value": value }),
        Transform::Invert { min, max } => json!({ "type": "invert", "min": min, "max": max }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_rules_file;

    const FILE: &str = r#"{
      "rules": [
        {
          "id": "temp-alert",
          "name": "Too hot",
          "trigger": { "type": "on_threshold", "address": "/sensors/temp", "above": 30.0 },
          "conditions": [ { "address": "/system/mode", "op": "eq", "value": "live" } ],
          "actions": [
            { "type": "set", "address": "/alarm", "value": true },
            { "type": "delay", "milliseconds": 500 },
            { "type": "publish", "address": "/alerts/heat", "value": { "level": 2 } }
          ],
          "cooldown": 2.5
        },
        {
          "id": "fader",
          "enabled": false,
          "trigger": { "type": "on_change", "pattern": "/osc/fader/*" },
          "actions": [
            { "type": "set_from_trigger", "address": "/lights/master",
              "transform": { "type": "scale", "factor": 255.0, "offset": 0.0 } }
          ]
        },
        {
          "id": "tick",
          "trigger": { "type": "on_interval", "seconds": 10 },
          "actions": [ { "type": "publish", "address": "/clock", "signal": "stream" } ]
        }
      ]
    }"#;

    #[test]
    fn a_rendered_file_reads_back_as_the_same_rules() {
        let rules = parse_rules_file(FILE).unwrap();
        let text = render_rules_file(&rules);
        let again = parse_rules_file(&text).unwrap();
        assert_eq!(
            serde_json::to_value(&rules).unwrap(),
            serde_json::to_value(&again).unwrap()
        );
        assert_eq!(render_rules_file(&again), text, "rendering is stable");
    }

    #[test]
    fn the_file_uses_the_documented_spelling() {
        let text = render_rules_file(&parse_rules_file(FILE).unwrap());
        assert!(text.contains("\"type\": \"on_threshold\""));
        assert!(text.contains("\"factor\": 255.0"));
        assert!(text.contains("\"cooldown\": 2.5"));
        assert!(!text.contains("\"secs\""), "no serde Duration in the file");
        assert!(
            !text.contains("\"name\": \"fader\""),
            "a name equal to the id is left out"
        );
    }
}
