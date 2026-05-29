//! Pluggable parameter storage behind [`RouterState`](crate::RouterState).
//!
//! `RouterState` owns its parameter store through the [`StateBackend`] trait so
//! the in-memory default and a durable, distributed backend can be swapped
//! without changing the router or the handlers. The trait is deliberately
//! synchronous: the SET/GET hot path must never await, and a sync trait keeps
//! this WASM-safe and free of any async-network dependency. A durable backend
//! (DefraDB, behind the `defra-state` feature) keeps a write-through cache so
//! these calls stay synchronous and do their network work off this path.

use std::time::Duration;

use clasp_core::state::{ParamState, StateStore, StateStoreConfig, UpdateError};
use clasp_core::{Ttl, Value};
use parking_lot::RwLock;

/// Parameter storage backend behind `RouterState`.
///
/// Every method is synchronous and non-blocking on the network. Implementors
/// own revision tracking, conflict resolution, and per-param TTL semantics
/// (the in-memory store delegates these to [`StateStore`]).
pub trait StateBackend: Send + Sync {
    /// Get a parameter value.
    fn get(&self, address: &str) -> Option<Value>;

    /// Get the full parameter state (value, revision, writer, TTL, lock).
    fn get_state(&self, address: &str) -> Option<ParamState>;

    /// Apply a write, returning the new revision. Honors optimistic revision
    /// checks, locks, conflict strategy, and TTL exactly as [`StateStore::set`].
    #[allow(clippy::too_many_arguments)]
    fn set(
        &self,
        address: &str,
        value: Value,
        writer: &str,
        revision: Option<u64>,
        lock: bool,
        unlock: bool,
        ttl: Option<Ttl>,
    ) -> Result<u64, UpdateError>;

    /// All parameters whose address matches the glob `pattern`.
    fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)>;

    /// Remove params past the given TTL, returning the number removed.
    fn cleanup_stale(&self, ttl: Duration) -> usize;

    /// Number of parameters held.
    fn len(&self) -> usize;

    /// Whether no parameters are held.
    fn is_empty(&self) -> bool;

    /// Drop all parameters.
    fn clear(&self);
}

/// Number of parameter store shards. Each shard is an independent `StateStore`
/// behind its own lock, so concurrent SETs to different addresses do not
/// serialize through a single global writer lock. Power of two for masking.
const STATE_SHARD_COUNT: usize = 16;

/// Address-sharded in-memory parameter store. Replaces a single global write
/// lock with `STATE_SHARD_COUNT` independent `StateStore`s keyed by address
/// hash. Revisions are per-parameter, so there is no cross-shard invariant to
/// keep: an address always maps to the same shard, and that shard owns its
/// params' revision and TTL state in full. This is the default backend, with
/// no external dependencies.
pub struct InMemoryStateBackend {
    shards: Box<[RwLock<StateStore>]>,
}

impl InMemoryStateBackend {
    /// Create a sharded store, dividing the capacity limit across shards so the
    /// aggregate limit is preserved rather than multiplied by the shard count.
    pub fn new(config: StateStoreConfig) -> Self {
        let per_shard = StateStoreConfig {
            max_params: config
                .max_params
                .map(|m| m.div_ceil(STATE_SHARD_COUNT).max(1)),
            ..config
        };
        let shards = (0..STATE_SHARD_COUNT)
            .map(|_| RwLock::new(StateStore::with_config(per_shard.clone())))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self { shards }
    }

    /// Select the shard owning `address` via an FNV-1a hash masked to the
    /// (power-of-two) shard count.
    #[inline]
    fn shard(&self, address: &str) -> &RwLock<StateStore> {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in address.as_bytes() {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        &self.shards[(hash as usize) & (STATE_SHARD_COUNT - 1)]
    }
}

impl StateBackend for InMemoryStateBackend {
    // The hot-path methods are `#[inline]` so dispatching the param store
    // through the trait keeps the exact codegen of the previous direct field
    // access (no call boundary) even without cross-crate LTO.
    #[inline]
    fn get(&self, address: &str) -> Option<Value> {
        self.shard(address).read().get_value(address).cloned()
    }

    #[inline]
    fn get_state(&self, address: &str) -> Option<ParamState> {
        self.shard(address).read().get(address).cloned()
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
        self.shard(address)
            .write()
            .set(address, value, writer, revision, lock, unlock, ttl)
    }

    fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)> {
        self.shards
            .iter()
            .flat_map(|s| {
                s.read()
                    .get_matching(pattern)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn cleanup_stale(&self, ttl: Duration) -> usize {
        self.shards
            .iter()
            .map(|s| s.write().cleanup_stale(ttl))
            .sum()
    }

    fn len(&self) -> usize {
        self.shards.iter().map(|s| s.read().len()).sum()
    }

    fn is_empty(&self) -> bool {
        self.shards.iter().all(|s| s.read().is_empty())
    }

    fn clear(&self) {
        for shard in self.shards.iter() {
            shard.write().clear();
        }
    }
}
