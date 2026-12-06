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
    /// Optional journal for state persistence and replay
    #[cfg(feature = "journal")]
    journal: Option<Arc<dyn Journal>>,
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
    /// [`ClusterRevisions`](clasp_core::state::ClusterRevisions) and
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
        self.journal = Some(journal);
    }

    /// Get a reference to the journal (if configured)
    #[cfg(feature = "journal")]
    pub fn journal(&self) -> Option<&Arc<dyn Journal>> {
        self.journal.as_ref()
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

        // Fire-and-forget journal append
        #[cfg(feature = "journal")]
        if let Some(ref journal) = self.journal {
            let entry = JournalEntry::from_set(
                msg.address.clone(),
                msg.value.clone(),
                result,
                writer.clone(),
                clasp_core::time::now(),
            );
            let journal = Arc::clone(journal);
            tokio::spawn(async move {
                let _ = journal.append(entry).await;
            });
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

    /// Record a PUBLISH event in the journal (fire-and-forget)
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
            let journal = Arc::clone(journal);
            tokio::spawn(async move {
                let _ = journal.append(entry).await;
            });
        }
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

        SnapshotMessage { params }
    }

    /// Create a full snapshot
    pub fn full_snapshot(&self) -> SnapshotMessage {
        self.snapshot("**")
    }

    /// Recover state from journal snapshot and replay entries.
    ///
    /// Loads the most recent snapshot, then replays any entries appended after
    /// the snapshot was taken. This enables crash recovery.
    #[cfg(feature = "journal")]
    pub async fn recover_from_journal(&self) -> std::result::Result<usize, String> {
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| "No journal configured".to_string())?;

        let mut recovered = 0;

        // Load snapshot if available
        if let Ok(Some(snapshots)) = journal.load_snapshot().await {
            for snap in &snapshots {
                let _ = self.set(
                    &snap.address,
                    snap.value.clone(),
                    &snap.writer,
                    Some(snap.revision),
                    false,
                    false,
                    None,
                );
                recovered += 1;
            }
            tracing::info!("Recovered {} params from journal snapshot", recovered);
        }

        // Replay entries since the snapshot
        // For simplicity, replay all SET entries (they're idempotent with LWW)
        if let Ok(entries) = journal.since(0, None).await {
            for entry in &entries {
                if entry.msg_type == 0x21 {
                    // SET
                    if let Some(revision) = entry.revision {
                        let _ = self.set(
                            &entry.address,
                            entry.value.clone(),
                            &entry.author,
                            Some(revision),
                            false,
                            false,
                            None,
                        );
                        recovered += 1;
                    }
                }
            }
            tracing::info!(
                "Replayed {} journal entries ({} were SET operations)",
                entries.len(),
                entries.iter().filter(|e| e.msg_type == 0x21).count()
            );
        }

        Ok(recovered)
    }

    /// Save current state as a journal snapshot.
    #[cfg(feature = "journal")]
    pub async fn save_snapshot(&self) -> std::result::Result<u64, String> {
        let journal = self
            .journal
            .as_ref()
            .ok_or_else(|| "No journal configured".to_string())?;

        let all_params = self.get_matching("**");
        let snapshots: Vec<clasp_journal::ParamSnapshot> = all_params
            .into_iter()
            .map(|(address, state)| clasp_journal::ParamSnapshot {
                address,
                value: state.value,
                revision: state.revision,
                writer: state.writer,
                timestamp: state.timestamp,
            })
            .collect();

        journal
            .snapshot(&snapshots)
            .await
            .map_err(|e| e.to_string())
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn test_sharded_params_distinct_addresses() {
        // Many distinct addresses written concurrently must all land, and the
        // aggregate count across shards must equal the number written.
        let state = Arc::new(RouterState::new());
        const WRITERS: usize = 8;
        const PER_WRITER: usize = 500;

        let handles: Vec<_> = (0..WRITERS)
            .map(|w| {
                let state = Arc::clone(&state);
                thread::spawn(move || {
                    for i in 0..PER_WRITER {
                        let addr = format!("/w{}/addr{}", w, i);
                        state
                            .set(
                                &addr,
                                Value::Int(i as i64),
                                &format!("session{}", w),
                                None,
                                false,
                                false,
                                None,
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        assert_eq!(state.len(), WRITERS * PER_WRITER);
        // Spot-check values across the shard space.
        assert_eq!(state.get("/w0/addr0"), Some(Value::Int(0)));
        assert_eq!(state.get("/w7/addr499"), Some(Value::Int(499)));
        // A full snapshot must see every param regardless of shard.
        assert_eq!(state.full_snapshot().params.len(), WRITERS * PER_WRITER);
    }

    #[test]
    fn test_sharded_params_same_address_lww() {
        // Concurrent writes to the SAME address (same shard) must serialize to
        // a consistent final state with a monotonic revision.
        let state = Arc::new(RouterState::new());
        let accepted = Arc::new(AtomicU64::new(0));
        const WRITERS: usize = 8;
        const PER_WRITER: usize = 200;

        let handles: Vec<_> = (0..WRITERS)
            .map(|w| {
                let state = Arc::clone(&state);
                let accepted = Arc::clone(&accepted);
                thread::spawn(move || {
                    for i in 0..PER_WRITER {
                        // No optimistic lock: last-writer-wins. Tally accepted
                        // writes rather than assuming all succeed.
                        if state
                            .set(
                                "/contended",
                                Value::Int(i as i64),
                                &format!("session{}", w),
                                None,
                                false,
                                false,
                                None,
                            )
                            .is_ok()
                        {
                            accepted.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        // One address routes to one shard, so exactly one param exists, and its
        // revision must equal the number of accepted writes: no lost updates and
        // no double counting across the shard lock.
        assert_eq!(state.len(), 1);
        let st = state.get_state("/contended").unwrap();
        assert_eq!(st.revision, accepted.load(Ordering::Relaxed));
    }

    #[test]
    fn test_basic_state() {
        let state = RouterState::new();

        state
            .set(
                "/test/value",
                Value::Float(0.5),
                &"session1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();

        let value = state.get("/test/value").unwrap();
        assert_eq!(value, Value::Float(0.5));
    }

    #[test]
    fn test_snapshot() {
        let state = RouterState::new();

        state
            .set(
                "/test/a",
                Value::Float(1.0),
                &"s1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();
        state
            .set(
                "/test/b",
                Value::Float(2.0),
                &"s1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();
        state
            .set(
                "/other/c",
                Value::Float(3.0),
                &"s1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();

        let snapshot = state.snapshot("/test/**");
        assert_eq!(snapshot.params.len(), 2);
    }

    #[test]
    fn test_register_signals() {
        use clasp_core::SignalType;

        let state = RouterState::new();

        let signals = vec![
            SignalDefinition {
                address: "/test/signal1".to_string(),
                signal_type: SignalType::Param,
                datatype: Some("float".to_string()),
                access: None,
                meta: None,
            },
            SignalDefinition {
                address: "/test/signal2".to_string(),
                signal_type: SignalType::Event,
                datatype: Some("bool".to_string()),
                access: None,
                meta: None,
            },
        ];

        assert!(state.register_signals(signals));
        assert_eq!(state.signal_count(), 2);

        let queried = state.query_signals("/test/**");
        assert_eq!(queried.len(), 2);
    }

    /// The registry holds at most `max_signals` addresses. An announcement
    /// that would add more is refused whole; replacing what is held is not.
    #[test]
    fn announced_signals_stop_at_max_signals() {
        let state = RouterState::with_config(RouterStateConfig {
            param_config: StateStoreConfig::unlimited(),
            signal_ttl: None,
            max_signals: Some(2),
        });
        let signal = |address: &str, datatype: &str| SignalDefinition {
            address: address.to_string(),
            signal_type: clasp_core::SignalType::Param,
            datatype: Some(datatype.to_string()),
            access: None,
            meta: None,
        };
        let datatype = |address: &str| {
            state
                .query_signals(address)
                .first()
                .and_then(|s| s.datatype.clone())
        };

        assert!(state.register_signals(vec![signal("/a", "float"), signal("/b", "float")]));
        assert!(!state.register_signals(vec![signal("/c", "float")]));
        assert!(!state.register_signals(vec![signal("/a", "int"), signal("/c", "int")]));
        assert_eq!(
            datatype("/a").as_deref(),
            Some("float"),
            "none of it registered"
        );
        assert!(state.register_signals(vec![signal("/a", "int"), signal("/a", "bool")]));
        assert_eq!(datatype("/a").as_deref(), Some("bool"));
        assert_eq!(state.signal_count(), 2);
        assert!(state.query_signals("/c").is_empty());
    }

    #[test]
    fn test_cleanup_stale_signals() {
        use clasp_core::SignalType;

        let config = RouterStateConfig {
            param_config: StateStoreConfig::unlimited(),
            signal_ttl: Some(Duration::from_millis(10)),
            max_signals: None,
        };
        let state = RouterState::with_config(config);

        let signals = vec![SignalDefinition {
            address: "/test/signal".to_string(),
            signal_type: SignalType::Param,
            datatype: Some("float".to_string()),
            access: None,
            meta: None,
        }];

        assert!(state.register_signals(signals));
        assert_eq!(state.signal_count(), 1);

        // Immediate cleanup should remove nothing
        let removed = state.cleanup_stale_signals(Duration::from_millis(10));
        assert_eq!(removed, 0);

        // Wait and cleanup
        std::thread::sleep(Duration::from_millis(15));
        let removed = state.cleanup_stale_signals(Duration::from_millis(10));
        assert_eq!(removed, 1);
        assert_eq!(state.signal_count(), 0);
    }

    #[test]
    fn test_cleanup_stale_all() {
        use clasp_core::SignalType;

        let config = RouterStateConfig {
            param_config: StateStoreConfig::with_limits(1000, 1), // 1 second TTL
            signal_ttl: Some(Duration::from_millis(10)),
            max_signals: None,
        };
        let state = RouterState::with_config(config);

        // Add a param and signal
        state
            .set(
                "/test/param",
                Value::Float(1.0),
                &"s1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();

        let signals = vec![SignalDefinition {
            address: "/test/signal".to_string(),
            signal_type: SignalType::Param,
            datatype: Some("float".to_string()),
            access: None,
            meta: None,
        }];
        assert!(state.register_signals(signals));

        assert_eq!(state.len(), 1);
        assert_eq!(state.signal_count(), 1);

        // Wait for signal TTL to expire
        std::thread::sleep(Duration::from_millis(15));
        let (params_removed, signals_removed) = state.cleanup_stale();

        // Signal should be removed, param should still be there (1 second TTL)
        assert_eq!(signals_removed, 1);
        assert_eq!(params_removed, 0);
        assert_eq!(state.signal_count(), 0);
        assert_eq!(state.len(), 1);
    }
}
