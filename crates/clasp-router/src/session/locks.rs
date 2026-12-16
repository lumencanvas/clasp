//! The param locks a session holds, so they end with it.

use std::collections::HashSet;

use clasp_core::SetMessage;

/// The addresses a session has locked and not unlocked. Released when the
/// session ends: a client that reconnects is a new session, and could not
/// unlock what its last session held.
#[derive(Default)]
pub(crate) struct HeldLocks(parking_lot::Mutex<HashSet<String>>);

impl HeldLocks {
    /// Note what an applied `set` from this session did to its lock.
    pub(crate) fn note(&self, set: &SetMessage) {
        if set.lock {
            self.0.lock().insert(set.address.clone());
        } else if set.unlock {
            self.0.lock().remove(&set.address);
        }
    }

    /// The addresses still locked, once: for the session's end.
    pub(crate) fn take(&self) -> Vec<String> {
        self.0.lock().drain().collect()
    }
}
