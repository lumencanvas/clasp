//! The rules file format.
//!
//! A rules file is the JSON document described in the rules reference:
//!
//! ```json
//! {
//!   "rules": [
//!     {
//!       "id": "fan-on",
//!       "trigger": { "type": "on_threshold", "address": "/sensors/temp", "above": 30 },
//!       "actions": [{ "type": "set", "address": "/hvac/fan", "value": true }],
//!       "cooldown": 60
//!     }
//!   ]
//! }
//! ```
//!
//! Triggers, actions and transforms are tagged by `type` in snake case,
//! `name` defaults to the id, `enabled` to true, and `cooldown` is in seconds.
//! A bare array of rules is accepted too. Ids must be unique and not empty.
//!
//! [`Rule`]'s own serde form (externally tagged, `{"OnChange": {...}}`, with
//! every field given) was the only one the relay read before this format
//! existed. A rule in that form is still accepted, one rule at a time, so a
//! file that worked keeps working.

use std::time::Duration;

use clasp_core::{SignalType, Value};
use serde::Deserialize;

use crate::error::{Result, RulesError};
use crate::rule::{CompareOp, Condition, Rule, RuleAction, Transform, Trigger};

/// Parse a rules file. Every rule must parse; the first that does not is
/// reported with its position and id. A repeated id is an error: the engine
/// keeps one rule per id, so a second rule with the id would silently
/// replace the first.
pub fn parse_rules_file(json: &str) -> Result<Vec<Rule>> {
    read_rules(json, false).map(|(rules, _)| rules)
}

/// Parse a rules file as the 4.5 relay read one: as [`parse_rules_file`],
/// except that a rule with the id of an earlier rule replaces that rule,
/// which 4.5 did without a word. Each replacement is returned as a warning.
/// For a relay that must keep starting with a 4.5 file; reading one so is
/// deprecated.
pub fn parse_rules_file_replacing(json: &str) -> Result<(Vec<Rule>, Vec<String>)> {
    read_rules(json, true)
}

fn read_rules(json: &str, replace: bool) -> Result<(Vec<Rule>, Vec<String>)> {
    let document: serde_json::Value = serde_json::from_str(json)
        .map_err(|e| RulesError::InvalidRule(format!("rules file is not JSON: {e}")))?;
    let items = match document {
        serde_json::Value::Object(mut top) => match top.remove("rules") {
            Some(serde_json::Value::Array(items)) => items,
            _ => {
                return Err(RulesError::InvalidRule(
                    "a rules file is an object with a \"rules\" array".to_string(),
                ))
            }
        },
        serde_json::Value::Array(items) => items,
        _ => {
            return Err(RulesError::InvalidRule(
                "a rules file is an object with a \"rules\" array".to_string(),
            ))
        }
    };
    let rules = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| parse_rule(index, item))
        .collect::<Result<Vec<_>>>()?;
    let mut kept: Vec<Rule> = Vec::with_capacity(rules.len());
    let mut warnings = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for (index, rule) in rules.into_iter().enumerate() {
        if rule.id.is_empty() {
            return Err(RulesError::InvalidRule(format!("rule {index}: empty id")));
        }
        if let Some(earlier) = seen.insert(rule.id.clone(), index) {
            if !replace {
                return Err(RulesError::InvalidRule(format!(
                    "rule {index} ({}): rule {earlier} has the same id",
                    rule.id
                )));
            }
            warnings.push(format!(
                "rule {index} ({}) replaces rule {earlier}, which has the same id, as in 4.5. \
                 Give each rule its own id: reading a file with a repeated id is deprecated",
                rule.id
            ));
            kept.retain(|kept| kept.id != rule.id);
        }
        kept.push(rule);
    }
    Ok((kept, warnings))
}

fn parse_rule(index: usize, item: serde_json::Value) -> Result<Rule> {
    let id = item
        .get("id")
        .and_then(|id| id.as_str())
        .map(|id| format!(" ({id})"))
        .unwrap_or_default();
    match FileRule::deserialize(&item) {
        Ok(rule) => rule
            .into_rule()
            .map_err(|e| RulesError::InvalidRule(format!("rule {index}{id}: {e}"))),
        Err(e) => Rule::deserialize(&item)
            .map_err(|_| RulesError::InvalidRule(format!("rule {index}{id}: {e}"))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRule {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    trigger: FileTrigger,
    #[serde(default)]
    conditions: Vec<FileCondition>,
    actions: Vec<FileAction>,
    /// Seconds.
    #[serde(default)]
    cooldown: Option<f64>,
}

fn enabled_by_default() -> bool {
    true
}

// The variant names are the file's "on_*" type tags.
#[allow(clippy::enum_variant_names)]
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FileTrigger {
    OnChange {
        pattern: String,
    },
    OnThreshold {
        address: String,
        #[serde(default)]
        above: Option<f64>,
        #[serde(default)]
        below: Option<f64>,
    },
    OnEvent {
        pattern: String,
    },
    OnInterval {
        seconds: u64,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCondition {
    address: String,
    op: FileOp,
    value: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum FileOp {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FileAction {
    Set {
        address: String,
        value: Value,
    },
    Publish {
        address: String,
        #[serde(default)]
        value: Option<Value>,
        /// The signal type of the PUBLISH; an event unless given.
        #[serde(default)]
        signal: Option<SignalType>,
    },
    SetFromTrigger {
        address: String,
        #[serde(default)]
        transform: Option<FileTransform>,
    },
    Delay {
        milliseconds: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum FileTransform {
    Identity,
    Scale {
        factor: f64,
        #[serde(default)]
        offset: f64,
    },
    Clamp {
        min: f64,
        max: f64,
    },
    Threshold {
        value: f64,
        #[serde(default)]
        above: Option<Value>,
        #[serde(default)]
        below: Option<Value>,
    },
    Invert {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
    },
}

impl FileRule {
    fn into_rule(self) -> std::result::Result<Rule, String> {
        if self.actions.is_empty() {
            return Err("a rule needs at least one action".to_string());
        }
        let cooldown = match self.cooldown {
            None => None,
            Some(secs) => match Duration::try_from_secs_f64(secs) {
                Ok(cooldown) => Some(cooldown),
                Err(_) => return Err(format!("cooldown {secs} is not a number of seconds")),
            },
        };
        let trigger = match self.trigger {
            FileTrigger::OnChange { pattern } => Trigger::OnChange { pattern },
            FileTrigger::OnThreshold {
                address,
                above,
                below,
            } => {
                if above.is_none() && below.is_none() {
                    return Err("on_threshold needs \"above\", \"below\" or both".to_string());
                }
                Trigger::OnThreshold {
                    address,
                    above,
                    below,
                }
            }
            FileTrigger::OnEvent { pattern } => Trigger::OnEvent { pattern },
            FileTrigger::OnInterval { seconds } => Trigger::OnInterval { seconds },
        };
        let actions = self
            .actions
            .into_iter()
            .map(FileAction::into_action)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Rule {
            name: self.name.unwrap_or_else(|| self.id.clone()),
            id: self.id,
            enabled: self.enabled,
            trigger,
            conditions: self
                .conditions
                .into_iter()
                .map(|c| Condition {
                    address: c.address,
                    op: match c.op {
                        FileOp::Eq => CompareOp::Eq,
                        FileOp::Ne => CompareOp::Ne,
                        FileOp::Gt => CompareOp::Gt,
                        FileOp::Gte => CompareOp::Gte,
                        FileOp::Lt => CompareOp::Lt,
                        FileOp::Lte => CompareOp::Lte,
                    },
                    value: c.value,
                })
                .collect(),
            actions,
            cooldown,
        })
    }
}

impl FileAction {
    fn into_action(self) -> std::result::Result<RuleAction, String> {
        Ok(match self {
            FileAction::Set { address, value } => RuleAction::Set { address, value },
            FileAction::Publish {
                address,
                value,
                signal,
            } => RuleAction::Publish {
                address,
                signal: signal.unwrap_or(SignalType::Event),
                value,
            },
            FileAction::SetFromTrigger { address, transform } => RuleAction::SetFromTrigger {
                address,
                transform: match transform {
                    None => Transform::Identity,
                    Some(t) => t.into_transform()?,
                },
            },
            FileAction::Delay { milliseconds } => RuleAction::Delay { milliseconds },
        })
    }
}

impl FileTransform {
    fn into_transform(self) -> std::result::Result<Transform, String> {
        Ok(match self {
            FileTransform::Identity => Transform::Identity,
            FileTransform::Scale { factor, offset } => Transform::Scale {
                scale: factor,
                offset,
            },
            FileTransform::Clamp { min, max } => {
                if !(min.is_finite() && max.is_finite() && min <= max) {
                    return Err(format!("clamp needs min at most max, got {min} and {max}"));
                }
                Transform::Clamp { min, max }
            }
            FileTransform::Threshold {
                value,
                above,
                below,
            } => {
                // The engine's threshold gives true above the value and false
                // otherwise. Other outputs cannot be represented, and a rule
                // that silently ignored them would set the wrong value.
                let default_above = above.as_ref().is_none_or(|v| *v == Value::Bool(true));
                let default_below = below.as_ref().is_none_or(|v| *v == Value::Bool(false));
                if !(default_above && default_below) {
                    return Err(
                        "the threshold transform outputs true above its value and false \
                         otherwise; other \"above\" and \"below\" outputs are not supported"
                            .to_string(),
                    );
                }
                Transform::Threshold { value }
            }
            FileTransform::Invert { min, max } => Transform::Invert {
                min: min.unwrap_or(0.0),
                max: max.unwrap_or(1.0),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_format_parses() {
        let rules = parse_rules_file(
            r#"{
              "rules": [
                {
                  "id": "temp-alert",
                  "name": "High Temperature Alert",
                  "trigger": { "type": "on_threshold", "address": "/sensors/temp", "above": 30.0 },
                  "conditions": [{ "address": "/system/alerts-enabled", "op": "eq", "value": true }],
                  "actions": [
                    { "type": "set", "address": "/hvac/fan", "value": true },
                    { "type": "publish", "address": "/alerts/high-temp", "value": { "threshold": 30.0 } },
                    { "type": "set_from_trigger", "address": "/display/temp-f",
                      "transform": { "type": "scale", "factor": 1.8, "offset": 32 } },
                    { "type": "delay", "milliseconds": 500 }
                  ],
                  "cooldown": 60
                },
                {
                  "id": "mirror",
                  "enabled": false,
                  "trigger": { "type": "on_change", "pattern": "/lights/*/intensity" },
                  "actions": [{ "type": "set_from_trigger", "address": "/mirror",
                                "transform": { "type": "invert" } }]
                },
                {
                  "id": "tick",
                  "trigger": { "type": "on_interval", "seconds": 5 },
                  "actions": [{ "type": "publish", "address": "/tick", "signal": "stream" }]
                }
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(rules.len(), 3);

        let alert = &rules[0];
        assert_eq!(alert.name, "High Temperature Alert");
        assert!(alert.enabled);
        assert_eq!(alert.cooldown, Some(Duration::from_secs(60)));
        assert!(matches!(
            alert.trigger,
            Trigger::OnThreshold { above: Some(a), below: None, .. } if a == 30.0
        ));
        assert!(matches!(alert.conditions[0].op, CompareOp::Eq));
        assert!(matches!(
            &alert.actions[1],
            RuleAction::Publish {
                signal: SignalType::Event,
                value: Some(_),
                ..
            }
        ));
        assert!(matches!(
            alert.actions[2],
            RuleAction::SetFromTrigger { transform: Transform::Scale { scale, offset }, .. }
                if scale == 1.8 && offset == 32.0
        ));
        assert!(matches!(
            alert.actions[3],
            RuleAction::Delay { milliseconds: 500 }
        ));

        let mirror = &rules[1];
        assert_eq!(mirror.name, "mirror", "name defaults to the id");
        assert!(!mirror.enabled);
        assert!(matches!(
            mirror.actions[0],
            RuleAction::SetFromTrigger { transform: Transform::Invert { min, max }, .. }
                if min == 0.0 && max == 1.0
        ));

        assert!(matches!(
            rules[2].actions[0],
            RuleAction::Publish {
                signal: SignalType::Stream,
                value: None,
                ..
            }
        ));
    }

    /// The form the relay read before: a bare array of externally tagged
    /// rules with every field given.
    #[test]
    fn the_earlier_format_still_parses() {
        let rules = parse_rules_file(
            r#"[{"id": "r", "name": "r", "enabled": true,
                 "trigger": {"OnChange": {"pattern": "/in/**"}},
                 "actions": [{"Set": {"address": "/out", "value": 7}},
                             {"Publish": {"address": "/ev", "signal": "event", "value": true}}],
                 "cooldown": {"secs": 2, "nanos": 0}}]"#,
        )
        .unwrap();
        assert_eq!(rules.len(), 1);
        assert!(matches!(rules[0].trigger, Trigger::OnChange { .. }));
        assert_eq!(rules[0].cooldown, Some(Duration::from_secs(2)));
    }

    #[test]
    fn a_bad_rule_is_named_in_the_error() {
        let err = parse_rules_file(
            r#"{"rules": [
                 {"id": "ok", "trigger": {"type": "on_change", "pattern": "/a"},
                  "actions": [{"type": "set", "address": "/b", "value": 1}]},
                 {"id": "typo", "trigger": {"type": "on_chnage", "pattern": "/a"},
                  "actions": [{"type": "set", "address": "/b", "value": 1}]}
               ]}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("rule 1 (typo)"), "{err}");
        assert!(err.contains("on_chnage"), "{err}");

        for (json, needle) in [
            (
                r#"[{"id": "a", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set", "address": "/b", "value": 1}]},
                    {"id": "b", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set", "address": "/b", "value": 1}]},
                    {"id": "a", "trigger": {"type": "on_interval", "seconds": 1},
                     "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
                "rule 2 (a): rule 0 has the same id",
            ),
            (
                r#"[{"id": "", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
                "rule 0: empty id",
            ),
            (r#"{"rule": []}"#, "\"rules\" array"),
            ("7", "\"rules\" array"),
            ("{", "not JSON"),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"}, "actions": []}]"#,
                "at least one action",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_threshold", "address": "/a"},
                     "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
                "\"above\", \"below\"",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set_from_trigger", "address": "/b",
                                  "transform": {"type": "threshold", "value": 5, "above": 1.0, "below": 0.0}}]}]"#,
                "not supported",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set_from_trigger", "address": "/b",
                                  "transform": {"type": "threshold", "value": 5, "above": true, "below": 0}}]}]"#,
                "not supported",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set_from_trigger", "address": "/b",
                                  "transform": {"type": "threshold", "value": 5, "above": "hot"}}]}]"#,
                "not supported",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"}, "cooldown": -1,
                     "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
                "cooldown",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"}, "cooldown": 1e20,
                     "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
                "cooldown",
            ),
            (
                r#"[{"id": "x", "trigger": {"type": "on_change", "pattern": "/a"},
                     "actions": [{"type": "set_from_trigger", "address": "/b",
                                  "transform": {"type": "clamp", "min": 1, "max": 0}}]}]"#,
                "clamp",
            ),
        ] {
            let err = parse_rules_file(json).unwrap_err().to_string();
            assert!(err.contains(needle), "{json}: {err}");
        }
    }

    #[test]
    fn a_repeated_id_replaces_the_earlier_rule_when_read_as_4_5() {
        let json = r#"[{"id": "a", "trigger": {"type": "on_change", "pattern": "/a"},
                        "actions": [{"type": "set", "address": "/first", "value": 1}]},
                       {"id": "b", "trigger": {"type": "on_change", "pattern": "/b"},
                        "actions": [{"type": "set", "address": "/b", "value": 1}]},
                       {"id": "a", "trigger": {"type": "on_change", "pattern": "/a"},
                        "actions": [{"type": "set", "address": "/second", "value": 1}]}]"#;
        let (rules, warnings) = parse_rules_file_replacing(json).unwrap();
        let ids: Vec<&str> = rules.iter().map(|rule| rule.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert!(matches!(
            &rules[1].actions[0],
            RuleAction::Set { address, .. } if address == "/second"
        ));
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("rule 2 (a) replaces rule 0"),
            "{}",
            warnings[0]
        );

        let (_, none) = parse_rules_file_replacing(
            r#"[{"id": "a", "trigger": {"type": "on_change", "pattern": "/a"},
                 "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#,
        )
        .unwrap();
        assert!(none.is_empty());
        assert!(parse_rules_file_replacing(
            r#"[{"id": "", "trigger": {"type": "on_change", "pattern": "/a"},
                 "actions": [{"type": "set", "address": "/b", "value": 1}]}]"#
        )
        .is_err());
    }
}
