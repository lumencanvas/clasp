//! The param locks a session holds, so they end with it.

use std::collections::HashSet;

use clasp_core::SetMessage;

use crate::session::SessionId;
use crate::state::RouterState;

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

    /// Release every lock still held, for `holder`, the session that ended:
    /// in this pod's memory, and in the param buckets for strict ones.
    pub(crate) fn release(
        &self,
        holder: &SessionId,
        state: &RouterState,
        bus: &crate::bus_interest::BusInterest,
    ) {
        let locks: Vec<String> = self.0.lock().drain().collect();
        for address in &locks {
            state.release_lock(address, holder);
        }
        #[cfg(feature = "nats")]
        if let Some(store) = bus.param_store() {
            store.release_leases(holder, locks);
        }
        #[cfg(not(feature = "nats"))]
        let _ = bus;
    }
}
