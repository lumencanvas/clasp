//! Who is involved with one address: the sessions listening to it, the
//! sessions and rules that may change it, and the patterns clients hold.
//! Each list is capped and says how many there were in all, so a busy
//! address costs the page one bounded answer.

use std::collections::HashMap;

use clasp_core::{Address, SignalType};

use super::{AdminError, RouterAdmin, TAP_FEATURE};

/// A session listening to an address, and the pattern that matched.
#[derive(Clone, Debug)]
pub struct Listener {
    pub session: String,
    pub name: String,
    pub pattern: String,
}

/// Who may change an address.
#[derive(Clone, Debug, Default)]
pub struct Writers {
    /// The router lets any client write: it checks no tokens.
    pub open: bool,
    /// Sessions whose scopes allow a SET there, at most the limit asked.
    pub sessions: Vec<(String, String)>,
    /// How many sessions may, in all.
    pub total: usize,
    /// Rules with an action that writes it: id and name.
    pub rules: Vec<(String, String)>,
}

/// A subscription pattern and how many subscriptions hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternCount {
    pub pattern: String,
    pub holders: usize,
}

fn check(address: &str) -> Result<(), AdminError> {
    Address::parse(address)
        .map(|_| ())
        .map_err(|e| AdminError::InvalidAddress(e.to_string()))
}

impl RouterAdmin {
    /// Sessions subscribed to `address`, by name, at most `limit`, and how
    /// many in all. Built-in sessions such as a tap are left out.
    pub fn listeners(
        &self,
        address: &str,
        limit: usize,
    ) -> Result<(Vec<Listener>, usize), AdminError> {
        check(address)?;
        let mut found = Vec::new();
        for id in self.subscriptions.find_subscribers(address, None) {
            let Some(session) = self.sessions.get(&id).map(|s| s.clone()) else {
                continue;
            };
            if session.features.iter().any(|f| f == TAP_FEATURE) {
                continue;
            }
            let pattern = self
                .subscriptions
                .of_session(&id)
                .into_iter()
                .find(|s| s.matches(address, None))
                .map(|s| s.pattern.address().as_str().to_string())
                .unwrap_or_default();
            found.push(Listener {
                session: id,
                name: session.name.clone(),
                pattern,
            });
        }
        found.sort_by(|a, b| a.name.cmp(&b.name).then(a.session.cmp(&b.session)));
        let total = found.len();
        found.truncate(limit);
        Ok((found, total))
    }

    /// Who may set `address`: connected sessions whose scopes allow it, and
    /// rules that write it. The application's own write rules are not
    /// consulted here; they decide per value.
    pub fn writers(&self, address: &str, limit: usize) -> Result<Writers, AdminError> {
        check(address)?;
        let open = self.security_mode == clasp_core::SecurityMode::Open;
        let mut sessions: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter(|s| !s.features.iter().any(|f| f == TAP_FEATURE))
            .filter(|s| open || s.has_write_scope(address, SignalType::Param))
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        sessions.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        let total = sessions.len();
        sessions.truncate(limit);
        Ok(Writers {
            open,
            sessions,
            total,
            rules: self.rules_writing(address),
        })
    }

    #[cfg(feature = "rules")]
    fn rules_writing(&self, address: &str) -> Vec<(String, String)> {
        use clasp_rules::RuleAction;
        let Some(engine) = &self.rules else {
            return Vec::new();
        };
        engine
            .lock()
            .rules()
            .filter(|rule| {
                rule.actions.iter().any(|action| match action {
                    RuleAction::Set { address: a, .. }
                    | RuleAction::SetFromTrigger { address: a, .. } => a == address,
                    _ => false,
                })
            })
            .map(|rule| (rule.id.clone(), rule.name.clone()))
            .collect()
    }

    #[cfg(not(feature = "rules"))]
    fn rules_writing(&self, _address: &str) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Who wrote `revision` of the value at `address`: the session id, or
    /// `console:<name>`, `rule:<id>`. None once a later revision replaced
    /// it, so the answer is never a guess.
    pub fn writer_of(&self, address: &str, revision: u64) -> Option<String> {
        self.state
            .get_state(address)
            .filter(|state| state.revision == revision)
            .map(|state| state.writer)
    }

    /// Every subscription pattern, most held first, at most `limit`, and
    /// how many different patterns there are.
    pub fn patterns(&self, limit: usize) -> (Vec<PatternCount>, usize) {
        let mut counts: HashMap<String, usize> = HashMap::new();
        // The console's own taps are not clients.
        for pattern in self.subscriptions.patterns(|id| self.is_tap(id)) {
            *counts.entry(pattern).or_default() += 1;
        }
        let total = counts.len();
        let mut list: Vec<PatternCount> = counts
            .into_iter()
            .map(|(pattern, holders)| PatternCount { pattern, holders })
            .collect();
        list.sort_by(|a, b| b.holders.cmp(&a.holders).then(a.pattern.cmp(&b.pattern)));
        list.truncate(limit);
        (list, total)
    }
}
