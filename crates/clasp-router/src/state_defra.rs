//! DefraDB-backed parameter storage (feature `defra-state`).
//!
//! Wraps [`clasp_state_defra::DefraStateStore`] as a [`StateBackend`] so the
//! router can hold durable, persistent parameter state. The store is a
//! write-through cache: GET/SET hit an in-memory DashMap synchronously
//! (sub-100us) and writes flush to DefraDB on a background worker through the
//! bounded, coalescing write-back queue. On construction the store preloads its
//! cache from DefraDB, so a restarted node reloads its parameter state.
//!
//! Scope note: this wires the durable single-node path (scaling plan Phase 2).
//! The store's background poll-sync task is intentionally NOT started here. It
//! currently syncs remote changes into a disconnected clone of the cache
//! (`DefraStateStore::start_sync` clones the `DashMap` by value), so it would
//! be inert, and live cross-node Param convergence is Phase 3 of the plan.
//! Restart-and-reload works without it via the preload path. Fixing the
//! sync cache-sharing and enabling live convergence is tracked for Phase 3.

use std::time::Duration;

use clasp_core::state::{ParamState, UpdateError};
use clasp_core::{Ttl, Value};
use clasp_state_defra::{DefraStateConfig, DefraStateStore};

use crate::state_backend::StateBackend;

/// Durable parameter backend backed by DefraDB.
pub struct DefraStateBackend {
    store: DefraStateStore,
}

impl DefraStateBackend {
    /// Connect to DefraDB at `defra_url`, provision the schema, preload cached
    /// state, and start the background write-back worker.
    ///
    /// The write-back worker is detached; it drains the bounded queue and exits
    /// when this backend (and its store) is dropped.
    pub async fn new(defra_url: &str, config: DefraStateConfig) -> clasp_state_defra::Result<Self> {
        let store = DefraStateStore::new(defra_url, config).await?;
        // Drain write-back to DefraDB in the background. The poll-sync task is
        // intentionally not started; see the module docs.
        let _writer = store.start_writer();
        Ok(Self { store })
    }
}

impl StateBackend for DefraStateBackend {
    #[inline]
    fn get(&self, address: &str) -> Option<Value> {
        self.store.get(address)
    }

    #[inline]
    fn get_state(&self, address: &str) -> Option<ParamState> {
        self.store.get_state(address)
    }

    #[inline]
    fn set(
        &self,
        address: &str,
        value: Value,
        writer: &str,
        revision: Option<u64>,
        lock: bool,
        unlock: bool,
        ttl: Option<Ttl>,
    ) -> Result<u64, UpdateError> {
        self.store
            .set(address, value, writer, revision, lock, unlock, ttl)
    }

    fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)> {
        self.store.get_matching(pattern)
    }

    fn cleanup_stale(&self, ttl: Duration) -> usize {
        self.store.cleanup_stale(ttl)
    }

    fn len(&self) -> usize {
        self.store.len()
    }

    fn is_empty(&self) -> bool {
        self.store.is_empty()
    }

    fn clear(&self) {
        // Clear only the in-memory cache; persisted DefraDB state is durable.
        self.store.clear_cache();
    }
}
