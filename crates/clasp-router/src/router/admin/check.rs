//! "Check as": may a connected session read or write an address, and which
//! of its scopes decides; for a write with a value, whether the
//! application's write rules let it through. The same tests the router
//! applies to a SUBSCRIBE, a SET or a PUBLISH, asked without sending
//! anything.

use clasp_core::{Action, SecurityMode, SignalType, Value};

use super::{AdminError, RouterAdmin};

/// What to ask about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckAction {
    /// Receive values and signals at the address.
    Read,
    /// Set a value there.
    Set,
    /// Publish an event there.
    Publish,
}

/// The answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckAnswer {
    pub allowed: bool,
    /// The scope that allows it, as the token spells it. None when nothing
    /// allows it, or when the session holds no token on an open router.
    pub scope: Option<String>,
    /// The router checks no scopes for this session: it is open, or the
    /// session has no token and no scopes.
    pub open: bool,
    /// For a write with a value, on a router with write rules: Ok if they
    /// let it through, or the reason they refuse it. None otherwise.
    pub write_rules: Option<Result<(), String>>,
}

impl RouterAdmin {
    /// The value held at `address`, as the write rules read it.
    pub fn value(&self, address: &str) -> Option<Value> {
        self.state.get(address)
    }

    /// Ask about the session `id`. With a `value`, a set or publish is
    /// also put to the write rules, as the value would be sent. None if
    /// there is no such session here.
    pub fn check_as(
        &self,
        id: &str,
        action: CheckAction,
        address: &str,
        value: Option<&Value>,
    ) -> Result<Option<CheckAnswer>, AdminError> {
        clasp_core::Address::parse(address)
            .map_err(|e| AdminError::InvalidAddress(e.to_string()))?;
        let Some(session) = self.sessions.get(&id.to_string()).map(|s| s.clone()) else {
            return Ok(None);
        };
        let open = self.security_mode != SecurityMode::Authenticated
            || (session.scopes().is_empty() && !session.authenticated);
        let decides = |scope: &clasp_core::Scope| match action {
            CheckAction::Read => {
                matches!(scope.action(), Action::Read | Action::Admin)
                    && scope.allows(Action::Read, address)
            }
            CheckAction::Set => scope.allows_write(address, SignalType::Param),
            CheckAction::Publish => scope.allows_write(address, SignalType::Event),
        };
        let scope = session.scopes().iter().find(|s| decides(s));
        let write_rules = match (action, value, &self.write_validator) {
            (CheckAction::Set | CheckAction::Publish, Some(value), Some(validator)) => {
                Some(validator.validate_write(address, value, &session, &self.state))
            }
            _ => None,
        };
        Ok(Some(CheckAnswer {
            allowed: (open || scope.is_some()) && !matches!(write_rules, Some(Err(_))),
            scope: scope.map(|s| s.to_string()),
            open,
            write_rules,
        }))
    }
}
