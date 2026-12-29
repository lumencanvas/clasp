//! Put a write to the app config's write rules and say how each check
//! decided, for the operator trying a write in the console. Nothing is
//! written. The verdict is the one [`super::RuleWriteValidator`] gives.

use std::collections::BTreeMap;

use clasp_core::Value;
use serde::Serialize;

use super::{evaluate_single_check, match_address, AppConfig, CheckMode, Lookup, WriteCheck};

/// How the write rules decide a write.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Explained {
    /// The first rule whose path matches the address, as its index in
    /// `write_rules`. None: no rule covers the address, so the write goes
    /// through.
    pub rule: Option<usize>,
    /// The rule path's named segments, as the address fills them.
    pub captures: BTreeMap<String, String>,
    pub pre_checks: Vec<Checked>,
    /// Empty when they were not reached; `skipped` says why.
    pub checks: Vec<Checked>,
    pub skipped: Option<String>,
    pub passed: bool,
    /// What the writer is told when the write is refused. For a refusal on
    /// state it is the same whatever that state is, so it tells nothing.
    pub told: Option<String>,
}

/// One check's verdict.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Checked {
    pub passed: bool,
    /// Why it refused, naming the state it read.
    pub detail: Option<String>,
}

impl AppConfig {
    /// Decide a write of `value` at `address` by `subject` (None: a token
    /// that names nobody), reading state through `state`.
    pub fn explain(
        &self,
        subject: Option<&str>,
        address: &str,
        value: &Value,
        state: Lookup,
    ) -> Explained {
        let mut out = Explained {
            rule: None,
            captures: BTreeMap::new(),
            pre_checks: Vec::new(),
            checks: Vec::new(),
            skipped: None,
            passed: true,
            told: None,
        };
        let Some((index, rule, captures)) = self
            .write_rules
            .iter()
            .enumerate()
            .find_map(|(i, rule)| match_address(&rule.path, address).map(|c| (i, rule, c)))
        else {
            return out;
        };
        out.rule = Some(index);
        out.captures = captures
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let Some(subject) = subject else {
            out.passed = false;
            out.told = Some("Writing here needs a token that names its holder".into());
            out.skipped =
                Some("The rules decide by who writes, and this token names nobody.".into());
            return out;
        };
        let run = |checks: &[WriteCheck]| -> Vec<(Checked, Option<String>)> {
            checks
                .iter()
                .map(|check| {
                    match evaluate_single_check(check, &captures, subject, value, state, address) {
                        Ok(()) => (
                            Checked {
                                passed: true,
                                detail: None,
                            },
                            None,
                        ),
                        Err(refusal) => (
                            Checked {
                                passed: false,
                                detail: Some(refusal.detail),
                            },
                            Some(refusal.told),
                        ),
                    }
                })
                .collect()
        };
        let pre = run(&rule.pre_checks);
        let first_refused = |results: &[(Checked, Option<String>)]| {
            results.iter().find_map(|(_, told)| told.clone())
        };
        if let Some(told) = first_refused(&pre) {
            out.pre_checks = pre.into_iter().map(|(c, _)| c).collect();
            out.passed = false;
            out.told = Some(told);
            out.skipped =
                Some("A check that always runs refused, so the others were not reached.".into());
            return out;
        }
        out.pre_checks = pre.into_iter().map(|(c, _)| c).collect();
        if rule.allow_null_write && matches!(value, Value::Null) {
            out.skipped =
                Some("The value is null, which this rule lets through without its checks.".into());
            return out;
        }
        let main = run(&rule.checks);
        let passed = match rule.mode {
            _ if main.is_empty() => true,
            CheckMode::All => main.iter().all(|(c, _)| c.passed),
            CheckMode::Any => main.iter().any(|(c, _)| c.passed),
        };
        if !passed {
            out.passed = false;
            out.told = first_refused(&main);
        }
        out.checks = main.into_iter().map(|(c, _)| c).collect();
        out
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config() -> AppConfig {
        serde_json::from_value(serde_json::json!({
            "write_rules": [
                {
                    "path": "/chat/room/{roomId}/meta",
                    "pre_checks": [{"type": "state_null", "lookup": "/chat/room/{roomId}/ban/{session}"}],
                    "checks": [{"type": "state_field_equals_session", "lookup": "{address}",
                                "field": "creatorId", "allow_if_missing": true}]
                },
                {
                    "path": "/chat/user/{userId}/**",
                    "allow_null_write": true,
                    "mode": "any",
                    "checks": [{"type": "segment_equals_session", "segment": "userId"},
                               {"type": "require_value_field", "field": "by"}]
                }
            ]
        }))
        .unwrap()
    }

    fn state(pairs: &[(&str, Value)]) -> impl Fn(&str) -> Option<Value> {
        let map: HashMap<String, Value> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        move |address: &str| map.get(address).cloned()
    }

    fn creator(id: &str) -> Value {
        let mut map = HashMap::new();
        map.insert("creatorId".to_string(), Value::String(id.into()));
        Value::Map(map)
    }

    #[test]
    fn an_address_no_rule_covers_goes_through() {
        let none = state(&[]);
        let said = config().explain(Some("ann"), "/other/x", &Value::Int(1), &none);
        assert_eq!(said.rule, None);
        assert!(said.passed);
    }

    #[test]
    fn each_check_says_how_it_decided_and_the_writer_learns_nothing_of_state() {
        let held = state(&[("/chat/room/r1/meta", creator("bob"))]);
        let said = config().explain(Some("ann"), "/chat/room/r1/meta", &creator("ann"), &held);
        assert_eq!(said.rule, Some(0));
        assert_eq!(said.captures.get("roomId").map(String::as_str), Some("r1"));
        assert!(said.pre_checks[0].passed);
        assert!(!said.checks[0].passed);
        assert!(said.checks[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("/chat/room/r1/meta"));
        assert!(!said.passed);
        assert_eq!(said.told.as_deref(), Some(super::super::RULE_DENIED));

        let by_bob = config().explain(Some("bob"), "/chat/room/r1/meta", &creator("bob"), &held);
        assert!(by_bob.passed);
    }

    #[test]
    fn a_refused_pre_check_stops_the_rest() {
        let banned = state(&[("/chat/room/r1/ban/ann", Value::Bool(true))]);
        let said = config().explain(Some("ann"), "/chat/room/r1/meta", &creator("ann"), &banned);
        assert!(!said.passed);
        assert!(said.checks.is_empty());
        assert!(said.skipped.is_some());
    }

    #[test]
    fn any_mode_null_writes_and_nameless_tokens() {
        let none = state(&[]);
        let rules = config();
        let mine = rules.explain(Some("ann"), "/chat/user/ann/x", &Value::Int(1), &none);
        assert!(mine.passed, "one of two checks is enough");
        assert!(!mine.checks[1].passed);
        let theirs = rules.explain(Some("ann"), "/chat/user/bob/x", &Value::Int(1), &none);
        assert!(!theirs.passed);
        let cleared = rules.explain(Some("ann"), "/chat/user/bob/x", &Value::Null, &none);
        assert!(cleared.passed && cleared.skipped.is_some());
        let nameless = rules.explain(None, "/chat/user/bob/x", &Value::Int(1), &none);
        assert!(!nameless.passed);
    }
}
