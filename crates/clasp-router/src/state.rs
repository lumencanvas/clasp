//! Router state management

use clasp_core::state::{ClusterRevisions, ParamState, StateStoreConfig, UpdateError};
use clasp_core::{ParamValue, SetMessage, SignalDefinition, SnapshotMessage, Value};
use dashmap::DashMap;
use std::time::{Duration, Instant};

use crate::state_backend::{InMemoryStateBackend, ParamBackend, StateBackend};

#[cfg(feature = "journal")]
use clasp_core::SignalType;
#[cfg(feature = "journal")]
use clasp_journal::{Journal, JournalEntry};
#[cfg(feature = "journal")]
use std::sync::Arc;

use crate::SessionId;

#[cfg(feature = "journal")]
mod journal;
#[cfg(feature = "journal")]
mod journal_queue;
mod write_order;
#[cfg(feature = "journal")]
pub use journal_queue::JOURNAL_QUEUE_BYTES;

/// Signal entry with registration time for cleanup
#[derive(Debug, Clone)]
pub struct SignalEntry {
    /// The signal definition
    pub definition: SignalDefinition,
    /// When this signal was registered
    pub registered_at: Instant,
    /// Last time this signal was accessed or updated
    pub last_accessed: Instant,
}

/// Configuration for router state management
#[derive(Debug, Clone)]
pub struct RouterStateConfig {
    /// Parameter store configuration
    pub param_config: StateStoreConfig,
    /// TTL for signal definitions (None = never expire)
    pub signal_ttl: Option<Duration>,
    /// Maximum number of signals (None = unlimited)
    pub max_signals: Option<usize>,
}

impl Default for RouterStateConfig {
    fn default() -> Self {
        Self {
            param_config: StateStoreConfig::default(),
            signal_ttl: Some(Duration::from_secs(3600)), // 1 hour
            max_signals: Some(10_000),
        }
    }
}

impl RouterStateConfig {
    /// Create config with no limits (for backwards compatibility)
    pub fn unlimited() -> Self {
        Self {
            param_config: StateStoreConfig::unlimited(),
            signal_ttl: None,
            max_signals: None,
        }
    }
}

/// Listener callback type
type ListenerFn = Box<dyn Fn(&str, &Value) + Send + Sync>;

/// Global router state
pub struct RouterState {
    /// Parameter state store, accessed through the `StateBackend` trait. The
    /// default in-memory backend is sharded by address to avoid a global write
    /// lock; an optional durable backend is selected via the dispatch enum.
    params: ParamBackend,
    /// Change listeners (for reactive updates)
    listeners: DashMap<String, Vec<ListenerFn>>,
    /// Signal registry (announced signals from clients) with timestamps
    signals: DashMap<String, SignalEntry>,
    /// Configuration
    config: RouterStateConfig,
    /// Pod id the parameter store mints cluster revisions under, once cluster
    /// revision mode is on. `None` is the single-node default. Read only when
    /// the mode is switched on or inspected, never on the SET path.
    cluster_origin: parking_lot::RwLock<Option<String>>,
    /// Serializes applying and delivering writes to one address.
    write_order: write_order::WriteOrder,
    /// Optional journal for state persistence and replay
    #[cfg(feature = "journal")]
    journal: Option<journal_queue::JournalHandle>,
}

impl RouterState {
    pub fn new() -> Self {
        Self::with_config(RouterStateConfig::unlimited())
    }

    /// Create with specific configuration
    pub fn with_config(config: RouterStateConfig) -> Self {
        Self {
            params: ParamBackend::InMemory(InMemoryStateBackend::new(config.param_config.clone())),
            listeners: DashMap::new(),
            signals: DashMap::new(),
            config,
            cluster_origin: parking_lot::RwLock::new(None),
            write_order: write_order::WriteOrder::new(),
            #[cfg(feature = "journal")]
            journal: None,
        }
    }

    /// Build router state over a pre-constructed parameter backend, such as the
    /// DefraDB-backed durable store. Used by `Router::with_defra_state`.
    #[cfg(feature = "defra-state")]
    pub(crate) fn with_backend(params: ParamBackend, config: RouterStateConfig) -> Self {
        Self {
            params,
            listeners: DashMap::new(),
            signals: DashMap::new(),
            config,
            cluster_origin: parking_lot::RwLock::new(None),
            write_order: write_order::WriteOrder::new(),
            #[cfg(feature = "journal")]
            journal: None,
        }
    }

    /// Switch cluster revision mode on for this pod.
    ///
    /// From here on a local Param write mints a hybrid revision,
    /// `max(current_revision + 1, wall clock in microseconds)`, and is stamped
    /// with `pod_id` as its origin, so pods that share state over a signal bus
    /// can order each other's writes (see
    /// [`ClusterRevisions`] and
    /// [`apply_remote`](Self::apply_remote)). Off by default: a single node
    /// keeps the plain 1, 2, 3 sequence.
    ///
    /// The router calls this itself when it is served with a cross-pod signal
    /// bus, passing its own pod id, so there is normally no reason to call it.
    /// `pod_id` must be the id the bus delivers this pod's writes under.
    pub fn enable_cluster_revisions(&self, pod_id: &str) {
        self.set_cluster_revisions(ClusterRevisions::new(pod_id));
    }

    /// Switch cluster revision mode on with an explicit
    /// [`ClusterRevisions`], which may carry an injected clock. For tests that
    /// need deterministic revisions or simulated clock skew. When the router is
    /// later served with a signal bus it keeps this mode as long as the origin
    /// equals the router's pod id.
    pub fn set_cluster_revisions(&self, cluster: ClusterRevisions) {
        let mut origin = self.cluster_origin.write();
        *origin = Some(cluster.origin().to_string());
        self.params.set_cluster_revisions(cluster);
    }

    /// The pod id cluster revisions are minted under, or `None` when the state
    /// is in the single-node default mode.
    pub fn cluster_origin(&self) -> Option<String> {
        self.cluster_origin.read().clone()
    }

    /// Set the journal for state persistence and replay
    #[cfg(feature = "journal")]
    pub fn set_journal(&mut self, journal: Arc<dyn Journal>) {
        self.journal = Some(journal_queue::JournalHandle::new(journal));
    }

    /// Get a reference to the journal (if configured)
    #[cfg(feature = "journal")]
    pub fn journal(&self) -> Option<&Arc<dyn Journal>> {
        self.journal.as_ref().map(|handle| &handle.journal)
    }

    /// Register signals from an ANNOUNCE message, all or none. Returns
    /// false, registering nothing, when the addresses not yet registered
    /// among them would take the registry past `max_signals`. Replacing a
    /// definition already held is always accepted.
    #[must_use = "a false return means nothing was registered"]
    pub fn register_signals(&self, signals: Vec<SignalDefinition>) -> bool {
        if let Some(max) = self.config.max_signals {
            let new: std::collections::HashSet<&str> = signals
                .iter()
                .map(|signal| signal.address.as_str())
                .filter(|address| !self.signals.contains_key(*address))
                .collect();
            if self.signals.len() + new.len() > max {
                return false;
            }
        }
        let now = Instant::now();
        for signal in signals {
            let address = signal.address.clone();
            self.signals.insert(
                address,
                SignalEntry {
                    definition: signal,
                    registered_at: now,
                    last_accessed: now,
                },
            );
        }
        true
    }

    /// Query signals matching a pattern
    pub fn query_signals(&self, pattern: &str) -> Vec<SignalDefinition> {
        self.signals
            .iter()
            .filter(|entry| clasp_core::address::glob_match(pattern, entry.key()))
            .map(|entry| entry.value().definition.clone())
            .collect()
    }

    /// Get all registered signals
    pub fn all_signals(&self) -> Vec<SignalDefinition> {
        self.signals
            .iter()
            .map(|entry| entry.value().definition.clone())
            .collect()
    }

    /// Get signal count
    pub fn signal_count(&self) -> usize {
        self.signals.len()
    }

    /// Remove stale signals that haven't been accessed within the TTL
    /// Returns the number of signals removed
    pub fn cleanup_stale_signals(&self, ttl: Duration) -> usize {
        let now = Instant::now();
        let before = self.signals.len();
        self.signals
            .retain(|_, entry| now.duration_since(entry.last_accessed) < ttl);
        before - self.signals.len()
    }

    /// Remove stale params using the configured TTL
    /// Returns the number of params removed
    pub fn cleanup_stale_params(&self, ttl: Duration) -> usize {
        self.params.cleanup_stale(ttl)
    }

    /// Release the lock `holder` holds on `address`, leaving the param as
    /// it is. Returns whether it held one.
    pub fn release_lock(&self, address: &str, holder: &str) -> bool {
        self.params.release_lock(address, holder)
    }

    /// Run all cleanup operations using configured TTLs
    /// Returns (params_removed, signals_removed)
    pub fn cleanup_stale(&self) -> (usize, usize) {
        let params_removed = if let Some(ttl) = self.config.param_config.param_ttl {
            self.params.cleanup_stale(ttl)
        } else {
            0
        };

        let signals_removed = if let Some(ttl) = self.config.signal_ttl {
            self.cleanup_stale_signals(ttl)
        } else {
            0
        };

        (params_removed, signals_removed)
    }

    /// Get a parameter value
    pub fn get(&self, address: &str) -> Option<Value> {
        self.params.get(address)
    }

    /// Get full parameter state
    pub fn get_state(&self, address: &str) -> Option<ParamState> {
        self.params.get_state(address)
    }

    /// Set a parameter value
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &self,
        address: &str,
        value: Value,
        writer: &SessionId,
        revision: Option<u64>,
        lock: bool,
        unlock: bool,
        ttl: Option<clasp_core::Ttl>,
    ) -> Result<u64, UpdateError> {
        // The store consumes the value. Listeners need it afterwards by
        // reference, so only retain a clone when something is actually
        // listening on this address; otherwise move the value straight in and
        // skip the clone. The listener probe costs the same lookup either way.
        let result = if self.listeners.contains_key(address) {
            let result =
                self.params
                    .set(address, value.clone(), writer, revision, lock, unlock, ttl)?;
            if let Some(listeners) = self.listeners.get(address) {
                for listener in listeners.iter() {
                    listener(address, &value);
                }
            }
            result
        } else {
            self.params
                .set(address, value, writer, revision, lock, unlock, ttl)?
        };

        Ok(result)
    }

    /// Hold `address`'s place in the write order: apply a write and fan
    /// it out before dropping the guard, so subscribers get the writes to
    /// one address in revision order. Never hold two at once.
    pub(crate) fn write_order(&self, address: &str) -> parking_lot::MutexGuard<'_, ()> {
        self.write_order.hold(address)
    }

    /// Apply a SET message
    pub fn apply_set(&self, msg: &SetMessage, writer: &SessionId) -> Result<u64, UpdateError> {
        let result = self.set(
            &msg.address,
            msg.value.clone(),
            writer,
            msg.revision,
            msg.lock,
            msg.unlock,
            msg.ttl,
        )?;

        // Queue the journal append
        #[cfg(feature = "journal")]
        if let Some(ref journal) = self.journal {
            let entry = JournalEntry::from_set(
                msg.address.clone(),
                msg.value.clone(),
                result,
                writer.clone(),
                clasp_core::time::now(),
            );
            journal.push(entry);
        }

        Ok(result)
    }

    /// Apply a Param write that arrived from another pod over the signal bus.
    ///
    /// `revision` is the revision the publishing pod minted and `origin` is
    /// that pod's id (the bus delivers it with the signal). The write applies
    /// if and only if `(revision, origin)` is strictly greater than the pair
    /// this pod holds for the address: a higher revision wins, and at an equal
    /// revision the higher origin (string order) wins. Equal revision and equal
    /// origin is a duplicate and is not applied. Optimistic-lock and lock
    /// checks are bypassed, since the origin already resolved them. Returns
    /// whether state changed.
    ///
    /// Guaranteed: once every pod has received a write, all of them hold the
    /// write with the highest `(revision, origin)` for that address, whatever
    /// the delivery order and however often a write is redelivered.
    ///
    /// Not guaranteed:
    /// - a pod with no subscriber interest in the address is not sent the
    ///   write, so it holds no copy or a stale copy;
    /// - locks are not coordinated across pods;
    /// - revisions follow each pod's wall clock, so with clock skew larger
    ///   than the gap between two writes the pod with the faster clock wins.
    ///
    /// The remote apply is deliberately not journaled: the origin pod journaled
    /// the authoritative write, exactly as inbound bus Events are not
    /// re-journaled on the receiving pod.
    pub fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<clasp_core::Ttl>,
    ) -> bool {
        self.params
            .apply_remote(address, value, revision, origin, writer, ttl)
    }

    /// Apply a write the param buckets decided for `writer` (a strict
    /// write, see [`crate::param_store`]): `set` carries the revision it
    /// got there, minted on this pod, `origin`. It is journaled like a SET
    /// and applied like a write from another pod, so a newer value this pod
    /// already holds stands. Returns whether state changed.
    #[cfg(feature = "nats")]
    pub(crate) fn apply_decided(&self, set: &SetMessage, writer: &SessionId, origin: &str) -> bool {
        let Some(revision) = set.revision else {
            return false;
        };
        #[cfg(feature = "journal")]
        if let Some(ref journal) = self.journal {
            journal.push(JournalEntry::from_set(
                set.address.clone(),
                set.value.clone(),
                revision,
                writer.clone(),
                clasp_core::time::now(),
            ));
        }
        self.apply_remote(
            &set.address,
            set.value.clone(),
            revision,
            Some(origin),
            writer,
            set.ttl,
        )
    }

    /// Queue a PUBLISH event for the journal
    #[cfg(feature = "journal")]
    pub fn journal_publish(
        &self,
        address: &str,
        signal_type: SignalType,
        value: Option<&Value>,
        author: &str,
    ) {
        if let Some(ref journal) = self.journal {
            let entry = JournalEntry::from_publish(
                address.to_string(),
                signal_type,
                value.cloned().unwrap_or(Value::Null),
                author.to_string(),
                clasp_core::time::now(),
            );
            journal.push(entry);
        }
    }

    /// Drop from this pod's memory the params `eviction` lets go (see
    /// [`crate::param_store`]). Returns how many were dropped.
    #[cfg(feature = "nats")]
    pub(crate) fn evict_params(&self, eviction: &crate::state_backend::Eviction) -> usize {
        self.params.evict(eviction)
    }

    /// Get all parameters matching a pattern
    pub fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)> {
        self.params.get_matching(pattern)
    }

    /// Create a snapshot of all params matching a pattern
    pub fn snapshot(&self, pattern: &str) -> SnapshotMessage {
        let params: Vec<ParamValue> = self
            .get_matching(pattern)
            .into_iter()
            .map(|(address, state)| ParamValue {
                address,
                value: state.value,
                revision: state.revision,
                writer: Some(state.writer),
                timestamp: Some(state.timestamp),
            })
            .collect();

        SnapshotMessage {
            params,
            correlation_id: None,
        }
    }

    /// Create a full snapshot
    pub fn full_snapshot(&self) -> SnapshotMessage {
        self.snapshot("**")
    }

    /// Number of parameters
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Clear all state
    pub fn clear(&self) {
        self.params.clear()
    }
}

impl Default for RouterState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
