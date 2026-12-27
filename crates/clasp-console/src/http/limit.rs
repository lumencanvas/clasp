//! What a developer may reach: only addresses and patterns inside their
//! namespaces. Everyone else is not limited here; their role decides.

use axum::http::StatusCode;

use super::guard::Caller;
use super::ApiError;
use crate::namespaces;
use crate::users::Role;

impl Caller {
    /// A developer's namespaces; `None` for anyone not limited to some.
    pub(crate) fn namespaces(&self) -> Option<&[String]> {
        (self.user.role == Role::Developer).then_some(self.user.namespaces.as_slice())
    }

    /// Whether the caller may see the value at `address`.
    #[cfg_attr(not(feature = "rules"), allow(dead_code))]
    pub(crate) fn sees(&self, address: &str) -> bool {
        self.namespaces()
            .is_none_or(|mine| namespaces::holds(mine, address))
    }

    /// Refuse an address outside a developer's namespaces.
    pub(crate) fn may_address(&self, address: &str) -> Result<(), ApiError> {
        match self.namespaces() {
            Some(mine) if !namespaces::holds(mine, address) => Err(outside(mine, address)),
            _ => Ok(()),
        }
    }

    /// Refuse a pattern that could match anything outside a developer's
    /// namespaces.
    pub(crate) fn may_pattern(&self, pattern: &str) -> Result<(), ApiError> {
        match self.namespaces() {
            Some(mine) if !namespaces::covers(mine, pattern) => Err(outside(mine, pattern)),
            _ => Ok(()),
        }
    }
}

impl Caller {
    /// The patterns to read for `pattern`: itself, or for a developer
    /// asking for everything (`/**`), each of their namespaces. Any other
    /// pattern a developer gives must be inside them.
    pub(crate) fn within(&self, pattern: &str) -> Result<Vec<String>, ApiError> {
        match self.namespaces() {
            Some(mine) if pattern == "/**" => {
                Ok(mine.iter().map(|ns| format!("{ns}/**")).collect())
            }
            Some(_) => self
                .may_pattern(pattern)
                .map(|()| vec![pattern.to_string()]),
            None => Ok(vec![pattern.to_string()]),
        }
    }

    /// [`within`](Self::within) for a read that takes one pattern: a
    /// developer in several namespaces asking for everything picks one.
    pub(crate) fn one_within(&self, pattern: &str) -> Result<String, ApiError> {
        let mut patterns = self.within(pattern)?;
        match patterns.len() {
            1 => Ok(patterns.remove(0)),
            _ => Err(ApiError::bad(format!(
                "Search one of your namespaces at a time: {}.",
                patterns.join(", ")
            ))),
        }
    }
}

fn outside(mine: &[String], what: &str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        format!("{what} is outside where you work ({}).", mine.join(", ")),
    )
}
