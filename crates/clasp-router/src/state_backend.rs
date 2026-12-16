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

use clasp_core::state::{ClusterRevisions, ParamState, StateStore, StateStoreConfig, UpdateError};
use clasp_core::{Ttl, Value};
use parking_lot::RwLock;

#[cfg(any(feature = "nats", test))]
mod evict;
#[cfg(feature = "nats")]
pub(crate) use evict::Eviction;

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

    /// Apply a cross-pod write that originated on the pod `origin` at
    /// `revision`. It applies if and only if `(revision, origin)` is strictly
    /// greater than the local pair, so every pod that receives the same writes
    /// ends on the same one; optimistic and lock checks are bypassed. See
    /// [`ParamState::apply_remote`](clasp_core::state::ParamState::apply_remote)
    /// for the rule and its limits. Returns whether state changed. Used by the
    /// signal bus for immediate Param propagation; the default in-process build
    /// never calls it.
    fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool;

    /// Switch cluster revision mode on: from now on a local write mints a
    /// hybrid wall-clock revision and is stamped with this pod's id, instead of
    /// the plain 1, 2, 3 counter. See
    /// [`ClusterRevisions`]. Called once,
    /// before the router serves; calling it again replaces the mode.
    fn set_cluster_revisions(&self, cluster: ClusterRevisions);

    /// All parameters whose address matches the glob `pattern`.
    fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)>;

    /// Remove params past the given TTL, returning the number removed.
    fn cleanup_stale(&self, ttl: Duration) -> usize;

    /// Release the lock `holder` holds on `address`, if it holds one,
    /// leaving the param as it is: for a holder that is gone. Returns
    /// whether it did. A backend that cannot returns false, and the lock
    /// then lasts until the param expires.
    fn release_lock(&self, address: &str, holder: &str) -> bool {
        let _ = (address, holder);
        false
    }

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
    /// Create a sharded store, dividing the capacity limits across shards so
    /// the aggregate limits are preserved rather than multiplied by the shard
    /// count. Eviction and the namespace accounting are per shard.
    pub fn new(config: StateStoreConfig) -> Self {
        let per_shard = StateStoreConfig {
            max_params: config
                .max_params
                .map(|m| m.div_ceil(STATE_SHARD_COUNT).max(1)),
            max_bytes: config
                .max_bytes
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

    #[inline]
    fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        self.shard(address)
            .write()
            .apply_remote(address, value, revision, origin, writer, ttl)
    }

    fn set_cluster_revisions(&self, cluster: ClusterRevisions) {
        // Each shard mints for its own params, so each holds the mode. The
        // shards are not switched atomically with respect to one another; this
        // runs before the router serves, when there are no writers yet.
        for shard in self.shards.iter() {
            shard.write().set_cluster_revisions(Some(cluster.clone()));
        }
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

    fn release_lock(&self, address: &str, holder: &str) -> bool {
        self.shard(address).write().release_lock(address, holder)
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

/// Parameter storage selected at construction. The default build compiles only
/// the in-memory variant, so this is a single-variant enum and the match is
/// monomorphic and inlinable (zero overhead, confirmed by the `router_scaling`
/// SET benches). The durable variant is added behind the `defra-state` feature
/// and boxed so the common in-memory variant stays small.
pub(crate) enum ParamBackend {
    InMemory(InMemoryStateBackend),
    #[cfg(feature = "defra-state")]
    Defra(Box<crate::state_defra::DefraStateBackend>),
}

impl ParamBackend {
    /// See [`InMemoryStateBackend::evict`]. DefraDB holds params durably
    /// itself and evicts nothing here.
    #[cfg(feature = "nats")]
    pub(crate) fn evict(&self, eviction: &Eviction) -> usize {
        match self {
            Self::InMemory(b) => b.evict(eviction),
            #[cfg(feature = "defra-state")]
            Self::Defra(_) => 0,
        }
    }
}

impl StateBackend for ParamBackend {
    #[inline]
    fn get(&self, address: &str) -> Option<Value> {
        match self {
            Self::InMemory(b) => b.get(address),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.get(address),
        }
    }

    #[inline]
    fn get_state(&self, address: &str) -> Option<ParamState> {
        match self {
            Self::InMemory(b) => b.get_state(address),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.get_state(address),
        }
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
        match self {
            Self::InMemory(b) => b.set(address, value, writer, revision, lock, unlock, ttl),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.set(address, value, writer, revision, lock, unlock, ttl),
        }
    }

    #[inline]
    fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        match self {
            Self::InMemory(b) => b.apply_remote(address, value, revision, origin, writer, ttl),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.apply_remote(address, value, revision, origin, writer, ttl),
        }
    }

    fn set_cluster_revisions(&self, cluster: ClusterRevisions) {
        match self {
            Self::InMemory(b) => b.set_cluster_revisions(cluster),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.set_cluster_revisions(cluster),
        }
    }

    fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)> {
        match self {
            Self::InMemory(b) => b.get_matching(pattern),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.get_matching(pattern),
        }
    }

    fn cleanup_stale(&self, ttl: Duration) -> usize {
        match self {
            Self::InMemory(b) => b.cleanup_stale(ttl),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.cleanup_stale(ttl),
        }
    }

    fn release_lock(&self, address: &str, holder: &str) -> bool {
        match self {
            Self::InMemory(b) => b.release_lock(address, holder),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.release_lock(address, holder),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::InMemory(b) => b.len(),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.len(),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::InMemory(b) => b.is_empty(),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.is_empty(),
        }
    }

    fn clear(&self) {
        match self {
            Self::InMemory(b) => b.clear(),
            #[cfg(feature = "defra-state")]
            Self::Defra(b) => b.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn backend() -> InMemoryStateBackend {
        InMemoryStateBackend::new(StateStoreConfig::unlimited())
    }

    fn cluster_backend(origin: &str, now: &Arc<AtomicU64>) -> InMemoryStateBackend {
        let b = backend();
        let now = Arc::clone(now);
        b.set_cluster_revisions(ClusterRevisions::with_clock(
            origin,
            Arc::new(move || now.load(Ordering::SeqCst)),
        ));
        b
    }

    fn set(b: &dyn StateBackend, address: &str, value: i64) -> u64 {
        b.set(address, Value::Int(value), "s1", None, false, false, None)
            .unwrap()
    }

    #[test]
    fn default_backend_mints_the_plain_counter() {
        let b = backend();
        assert_eq!(set(&b, "/d/x", 1), 1);
        assert_eq!(set(&b, "/d/x", 2), 2);
        assert_eq!(set(&b, "/d/x", 3), 3);
        assert_eq!(b.get_state("/d/x").unwrap().origin, None);
    }

    #[test]
    fn cluster_revisions_reach_every_shard() {
        // Enough distinct addresses to land in all sixteen shards: every one
        // must mint from the clock and carry the pod id.
        let now = Arc::new(AtomicU64::new(1_000_000));
        let b = cluster_backend("pod-a", &now);
        for i in 0..256 {
            let address = format!("/s/{i}");
            assert_eq!(set(&b, &address, i), 1_000_000, "{address}");
            let state = b.get_state(&address).unwrap();
            assert_eq!(state.origin.as_deref(), Some("pod-a"), "{address}");
        }
    }

    #[test]
    fn two_backends_converge_on_the_higher_origin_at_equal_revision() {
        let now = Arc::new(AtomicU64::new(700));
        let a = cluster_backend("pod-a", &now);
        let b = cluster_backend("pod-b", &now);
        assert_eq!(set(&a, "/t/x", 1), 700);
        assert_eq!(set(&b, "/t/x", 2), 700);

        // Cross-deliver, as the bus would, in both orders.
        assert!(a.apply_remote("/t/x", Value::Int(2), 700, Some("pod-b"), "@remote", None));
        assert!(!b.apply_remote("/t/x", Value::Int(1), 700, Some("pod-a"), "@remote", None));
        // A redelivery is a duplicate on both.
        assert!(!a.apply_remote("/t/x", Value::Int(2), 700, Some("pod-b"), "@remote", None));

        assert_eq!(a.get("/t/x"), Some(Value::Int(2)));
        assert_eq!(b.get("/t/x"), Some(Value::Int(2)));
        assert_eq!(
            a.get_state("/t/x").unwrap().origin,
            b.get_state("/t/x").unwrap().origin
        );
    }

    #[test]
    fn a_pod_with_no_history_outranks_fifty_writes_elsewhere() {
        let now = Arc::new(AtomicU64::new(1_000_000));
        let a = cluster_backend("pod-a", &now);
        let b = cluster_backend("pod-b", &now);
        for i in 0..50 {
            now.fetch_add(3, Ordering::SeqCst);
            set(&a, "/m/x", i);
        }
        now.fetch_add(3, Ordering::SeqCst);
        let rev = set(&b, "/m/x", 999);
        assert!(a.apply_remote("/m/x", Value::Int(999), rev, Some("pod-b"), "@remote", None));
        assert_eq!(a.get("/m/x"), Some(Value::Int(999)));
    }

    #[test]
    fn a_skewed_pod_still_moves_forward_past_a_remote_revision() {
        // Pod A's clock is far behind pod B's. After adopting B's write, A's
        // next local write must outrank it, not fall back to A's own clock.
        let slow = Arc::new(AtomicU64::new(1_000));
        let a = cluster_backend("pod-a", &slow);
        assert!(a.apply_remote(
            "/k/x",
            Value::Int(1),
            9_000_000,
            Some("pod-b"),
            "@remote",
            None
        ));
        assert_eq!(set(&a, "/k/x", 2), 9_000_001);
    }
}
