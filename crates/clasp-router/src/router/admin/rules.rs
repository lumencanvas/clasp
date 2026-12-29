//! The router's rules, live: list them, turn one on or off, add or replace
//! one, remove one. Changes apply to the running engine at once; keeping
//! them past a restart is the host's job (the relay writes its rules file).

use clasp_rules::{Rule, RuleAction, RulesError, Trigger};

use super::RouterAdmin;

/// A rule and how it has run since it was added or last replaced.
#[derive(Debug, Clone)]
pub struct RuleInfo {
    pub rule: Rule,
    pub fired: u64,
    /// How long ago it last fired.
    pub last_fired: Option<std::time::Duration>,
}

impl RouterAdmin {
    /// Whether the router runs a rules engine. Without one, the rest of
    /// these say so.
    pub fn has_rules(&self) -> bool {
        self.rules.is_some()
    }

    fn engine(
        &self,
    ) -> Result<&std::sync::Arc<parking_lot::Mutex<clasp_rules::RulesEngine>>, RulesError> {
        self.rules
            .as_ref()
            .ok_or_else(|| RulesError::InvalidRule("this router runs no rules engine".into()))
    }

    /// Every rule, by id, with how it has run.
    pub fn rules(&self) -> Vec<RuleInfo> {
        let Some(engine) = &self.rules else {
            return Vec::new();
        };
        let engine = engine.lock();
        let mut rules: Vec<RuleInfo> = engine
            .rules()
            .map(|rule| {
                let (fired, last) = engine.firings(&rule.id);
                RuleInfo {
                    rule: rule.clone(),
                    fired,
                    last_fired: last.map(|at| at.elapsed()),
                }
            })
            .collect();
        rules.sort_by(|a, b| a.rule.id.cmp(&b.rule.id));
        rules
    }

    /// Turn the rule `id` on or off.
    pub fn set_rule_enabled(&self, id: &str, enabled: bool) -> Result<(), RulesError> {
        self.engine()?.lock().set_enabled(id, enabled)
    }

    /// Add `rule`, or replace the rule with its id. True if it replaced one.
    /// Its addresses must be valid. The router does not run interval
    /// triggers itself: its host does, from [`rules`](Self::rules) or the
    /// engine (the relay checks the live engine every second).
    pub fn put_rule(&self, rule: Rule) -> Result<bool, RulesError> {
        check(&rule)?;
        let engine = self.engine()?;
        let mut engine = engine.lock();
        let replaced = engine.get_rule(&rule.id).is_some();
        engine.add_rule(rule)?;
        Ok(replaced)
    }

    /// Remove the rule `id`.
    pub fn remove_rule(&self, id: &str) -> Result<(), RulesError> {
        self.engine()?.lock().remove_rule(id)
    }
}

/// The longest interval a rule may run on.
const MOST_INTERVAL_SECS: u64 = 366 * 24 * 60 * 60;

/// The addresses a rule names, checked as a client's would be, and its
/// numbers.
fn check(rule: &Rule) -> Result<(), RulesError> {
    let pattern = |p: &str| {
        clasp_core::Address::parse(p)
            .map(|_| ())
            .map_err(|e| RulesError::InvalidRule(format!("{p}: {e}")))
    };
    let concrete = |a: &str| {
        let parsed = clasp_core::Address::parse(a)
            .map_err(|e| RulesError::InvalidRule(format!("{a}: {e}")))?;
        if parsed.is_pattern() {
            return Err(RulesError::InvalidRule(format!(
                "{a}: an action writes one address, not a pattern"
            )));
        }
        Ok(())
    };
    match &rule.trigger {
        Trigger::OnChange { pattern: p } | Trigger::OnEvent { pattern: p } => pattern(p)?,
        Trigger::OnThreshold { address, .. } => concrete(address)?,
        Trigger::OnInterval { seconds } if !(1..=MOST_INTERVAL_SECS).contains(seconds) => {
            return Err(RulesError::InvalidRule(format!(
                "an interval is from 1 second to {MOST_INTERVAL_SECS} (a year)"
            )))
        }
        Trigger::OnInterval { .. } => {}
    }
    for condition in &rule.conditions {
        concrete(&condition.address)?;
    }
    for action in &rule.actions {
        match action {
            RuleAction::SetFromTrigger {
                transform: clasp_rules::Transform::Clamp { min, max },
                ..
            } if !(min.is_finite() && max.is_finite() && min <= max) => {
                return Err(RulesError::InvalidRule(format!(
                    "clamp needs min at most max, got {min} and {max}"
                )))
            }
            RuleAction::Set { address, .. }
            | RuleAction::Publish { address, .. }
            | RuleAction::SetFromTrigger { address, .. } => concrete(address)?,
            RuleAction::Delay { .. } => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Router, RouterConfig};
    use clasp_core::Value;
    use clasp_rules::{Rule, RuleAction, RulesEngine, Trigger};

    fn rule(id: &str, to: &str) -> Rule {
        Rule {
            id: id.into(),
            name: id.into(),
            enabled: true,
            trigger: Trigger::OnChange {
                pattern: "/in/**".into(),
            },
            conditions: vec![],
            actions: vec![RuleAction::Set {
                address: to.into(),
                value: Value::Int(1),
            }],
            cooldown: None,
        }
    }

    #[test]
    fn rules_are_added_replaced_switched_and_removed_live() {
        let admin = Router::new(RouterConfig::default())
            .with_rules(RulesEngine::new())
            .admin();
        assert!(admin.has_rules());
        assert!(!admin.put_rule(rule("a", "/out/a")).unwrap());
        assert!(
            admin.put_rule(rule("a", "/out/b")).unwrap(),
            "same id replaces"
        );
        assert_eq!(admin.rules().len(), 1);
        admin.set_rule_enabled("a", false).unwrap();
        assert!(!admin.rules()[0].rule.enabled);
        assert!(
            admin.put_rule(rule("b", "/out/*")).is_err(),
            "an action names one address"
        );
        admin.remove_rule("a").unwrap();
        assert!(admin.rules().is_empty());
        assert!(admin.remove_rule("a").is_err());
    }

    #[tokio::test]
    async fn a_rule_counts_its_firings_until_it_is_replaced() {
        let admin = Router::new(RouterConfig::default())
            .with_rules(RulesEngine::new())
            .admin();
        admin.put_rule(rule("a", "/out/a")).unwrap();
        assert_eq!(admin.rules()[0].fired, 0);
        assert!(admin.rules()[0].last_fired.is_none());
        admin.set("/in/x", Value::Int(5), "tester").await.unwrap();
        let info = &admin.rules()[0];
        assert_eq!(info.fired, 1);
        assert!(info.last_fired.is_some());
        admin.put_rule(rule("a", "/out/b")).unwrap();
        assert_eq!(admin.rules()[0].fired, 0, "a replaced rule counts again");
    }

    #[test]
    fn a_router_without_rules_says_so() {
        let admin = Router::new(RouterConfig::default()).admin();
        assert!(!admin.has_rules());
        assert!(admin.rules().is_empty());
        assert!(admin.put_rule(rule("a", "/out/a")).is_err());
    }
}
