//! Which cached values are current. The router sends a change only to the
//! subscriptions it matches, so a value cached any other way (the snapshot
//! after WELCOME, the reply to an earlier GET) can be out of date.

use clasp_core::Value;

use super::{Clasp, Subscriptions};

impl Subscriptions {
    /// Whether a subscription keeps the cached value of `address` current:
    /// one matches it and asks for every change. The router applies the
    /// loosest limits of a connection's matching subscriptions, so one
    /// without `epsilon` is enough; `max_rate` only delays the last value.
    pub(super) fn keep_current(&self, address: &str) -> bool {
        self.map.iter().any(|sub| {
            sub.limits.epsilon.is_none() && clasp_core::address::glob_match(&sub.pattern, address)
        })
    }
}

impl Clasp {
    /// The cached value of `address`, if a subscription keeps it current.
    pub(super) fn current(&self, address: &str) -> Option<Value> {
        if !self.subscriptions.keep_current(address) {
            return None;
        }
        self.params.get(address).map(|v| v.clone())
    }
}
