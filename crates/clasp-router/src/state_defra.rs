//! DefraDB-backed parameter storage (feature `defra-state`).
//!
//! Wraps [`clasp_state_defra::DefraStateStore`] as a [`StateBackend`] so the
//! router can hold durable, persistent parameter state. The store is a
//! write-through cache: GET/SET hit an in-memory DashMap synchronously
//! (sub-100us) and writes flush to DefraDB on a background worker through the
//! bounded, coalescing write-back queue. On construction the store preloads its
//! cache from DefraDB, so a restarted node reloads its parameter state.
//!
//! Cross-node convergence (Phase 3): a durable node converges on remote Param
//! state by two complementary paths. The signal bus delivers Param changes
//! immediately via `apply_remote` (best-effort: a dropped bus message is not
//! retried). The background poll-sync task (started here) is the healing path:
//! it merges any params whose DefraDB revision is newer than the local cache on
//! each `sync_interval`, into the store's live cache (shared via `Arc`, the fix
//! that makes poll-sync effective). So a pod that misses a bus message catches
//! up on the next sync rather than staying stale. DefraDB remains the durable
//! source of truth. On restart, the preload path reloads cached state before
//! serving.

use std::time::Duration;

use clasp_core::state::{ParamState, UpdateError};
use clasp_core::{Ttl, Value};
use clasp_state_defra::{DefraStateConfig, DefraStateStore};

use crate::state_backend::StateBackend;

/// Durable parameter backend backed by DefraDB.
pub struct DefraStateBackend {
    store: DefraStateStore,
    /// Holding the sync task's shutdown sender ends the background poll-sync
    /// when this backend is dropped (the task stops on send(true) or, as here,
    /// when the only sender drops and its `changed()` errors).
    _sync_shutdown: tokio::sync::watch::Sender<bool>,
}

impl DefraStateBackend {
    /// Connect to DefraDB at `defra_url`, provision the schema, preload cached
    /// state, and start the background write-back and poll-sync workers.
    ///
    /// Both workers are detached. The write-back worker drains the bounded queue
    /// and exits when the store is dropped (the store's `Drop` closes the
    /// queue). The poll-sync worker merges newer remote params into the shared
    /// cache each interval and exits when this backend drops the sync shutdown
    /// sender it holds.
    pub async fn new(defra_url: &str, config: DefraStateConfig) -> clasp_state_defra::Result<Self> {
        let store = DefraStateStore::new(defra_url, config).await?;
        // Drain write-back to DefraDB in the background.
        let _writer = store.start_writer();
        // Live cross-node convergence: poll-sync merges remote changes into the
        // store's live cache (shared via Arc). The signal bus propagates Param
        // changes immediately and best-effort; this heals anything it missed.
        let (sync_shutdown, sync_rx) = tokio::sync::watch::channel(false);
        let _sync = store.start_sync(sync_rx);
        Ok(Self {
            store,
            _sync_shutdown: sync_shutdown,
        })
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

    #[inline]
    fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        self.store
            .apply_remote(address, value, revision, writer, ttl)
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
