//! State management for Clasp params
//!
//! Provides conflict resolution and revision tracking for stateful parameters.

use crate::{ConflictStrategy, Ttl, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod index;
mod usage;
use usage::{param_bytes, Usage};

/// Eviction strategy when the state store reaches capacity
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EvictionStrategy {
    /// Evict least recently accessed entries (default)
    #[default]
    Lru,
    /// Evict oldest entries by creation time
    OldestFirst,
    /// Reject new entries when at capacity
    RejectNew,
}

/// Configuration for state store limits
#[derive(Debug, Clone)]
pub struct StateStoreConfig {
    /// Maximum number of parameters (None = unlimited)
    pub max_params: Option<usize>,
    /// Maximum bytes the parameters hold, as an estimate of their memory
    /// (None = unlimited). Eviction takes from the namespace (first address
    /// segment) holding the most bytes first.
    pub max_bytes: Option<usize>,
    /// Time-to-live for parameters without access (None = never expire)
    pub param_ttl: Option<Duration>,
    /// Strategy for eviction when at capacity
    pub eviction: EvictionStrategy,
}

impl Default for StateStoreConfig {
    fn default() -> Self {
        Self {
            max_params: Some(10_000),
            max_bytes: Some(128 * 1024 * 1024),
            param_ttl: Some(Duration::from_secs(3600)), // 1 hour
            eviction: EvictionStrategy::Lru,
        }
    }
}

impl StateStoreConfig {
    /// Create config with no limits (for backwards compatibility)
    pub fn unlimited() -> Self {
        Self {
            max_params: None,
            max_bytes: None,
            param_ttl: None,
            eviction: EvictionStrategy::Lru,
        }
    }

    /// Create config with custom limits
    pub fn with_limits(max_params: usize, ttl_secs: u64) -> Self {
        Self {
            max_params: Some(max_params),
            max_bytes: None,
            param_ttl: Some(Duration::from_secs(ttl_secs)),
            eviction: EvictionStrategy::Lru,
        }
    }
}

/// Clock used to mint cluster revisions: microseconds since the Unix epoch.
pub type RevisionClockFn = Arc<dyn Fn() -> u64 + Send + Sync + std::panic::RefUnwindSafe>;

/// Cluster revision mode for a node that shares Param state with other nodes.
///
/// Without it (the default) a node mints revisions as a plain per-param counter
/// (1, 2, 3 ...). That is exact and cheap on a single node, but two nodes that
/// each count from 1 cannot order each other's writes: a node with no history
/// for an address mints revision 1 and every node holding a longer history
/// drops it.
///
/// With it, a local write mints a hybrid revision,
/// `max(current_revision + 1, wall clock now in microseconds)`, and stamps the
/// write with this node's `origin` id:
///
/// - a node with no history mints a revision above every earlier write made
///   anywhere, given clocks that agree to within the gap between the writes;
/// - a node that has already seen a higher revision (its clock is behind)
///   still moves strictly forward, so revisions never repeat or go back;
/// - two nodes that mint the same revision are ordered by `origin` (see
///   [`ParamState::apply_remote`]), so every node picks the same winner.
///
/// Microseconds since the epoch are about 1.7e15 today, below 2^53, so a
/// revision still survives a round trip through a JavaScript number. Optimistic
/// locking is unaffected: a client echoes the revision it last observed.
/// The highest revision a param can hold: 2^53 - 1. Revisions stay exactly
/// representable as a JavaScript number and fit DefraDB's signed 64-bit
/// field. A cross-node write above it is rejected and a mint never exceeds it.
/// Wall-clock microseconds reach it around the year 2255.
pub const MAX_REVISION: u64 = (1 << 53) - 1;

/// Whether a cross-node write at `revision` may be applied: it must not be
/// above [`MAX_REVISION`].
///
/// There is deliberately no check against this node's clock. A node whose
/// clock runs slow must still adopt writes from nodes with correct clocks, or
/// it would diverge from them; that robustness is part of the cluster
/// revision contract. The cost is that a participant on the bus can pin an
/// address with a revision just under the ceiling, which is why the bus must
/// be reachable by trusted pods only.
pub fn remote_revision_acceptable(revision: u64) -> bool {
    revision <= MAX_REVISION
}

#[derive(Clone)]
pub struct ClusterRevisions {
    origin: String,
    /// `None` reads the system clock directly.
    clock: Option<RevisionClockFn>,
}

impl ClusterRevisions {
    /// Cluster revisions for the node `origin`, read from the system clock.
    ///
    /// `origin` must be unique among the nodes sharing state and must be the id
    /// the other nodes see this node's writes arrive under, or the equal
    /// revision tiebreak is not the same on every node.
    pub fn new(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            clock: None,
        }
    }

    /// Cluster revisions reading time from `clock` (microseconds since the Unix
    /// epoch). For tests: a fixed or stepped clock makes minted revisions
    /// deterministic and can simulate skew between nodes.
    pub fn with_clock(origin: impl Into<String>, clock: RevisionClockFn) -> Self {
        Self {
            origin: origin.into(),
            clock: Some(clock),
        }
    }

    /// This node's origin id, stamped on every local write.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Current time in microseconds since the Unix epoch.
    pub fn now(&self) -> u64 {
        match &self.clock {
            Some(clock) => clock(),
            None => current_timestamp(),
        }
    }

    /// Mint the revision for a local write over a param currently at
    /// `current` (0 for a param that does not exist yet).
    pub fn mint(&self, current: u64) -> u64 {
        current.saturating_add(1).max(self.now()).min(MAX_REVISION)
    }
}

impl std::fmt::Debug for ClusterRevisions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClusterRevisions")
            .field("origin", &self.origin)
            .field("injected_clock", &self.clock.is_some())
            .finish()
    }
}

/// State of a single parameter
#[derive(Debug, Clone)]
pub struct ParamState {
    /// Current value
    pub value: Value,
    /// Monotonic revision number
    pub revision: u64,
    /// Session ID of last writer
    pub writer: String,
    /// Timestamp of last write (microseconds)
    pub timestamp: u64,
    /// Timestamp of last access (microseconds) - for TTL eviction
    pub last_accessed: u64,
    /// Conflict resolution strategy
    pub strategy: ConflictStrategy,
    /// Lock holder (if locked)
    pub lock_holder: Option<String>,
    /// Metadata
    pub meta: Option<ParamMeta>,
    /// Id of the node that minted the current revision. `None` on a node that
    /// is not in cluster revision mode (see [`ClusterRevisions`]). Together
    /// with `revision` it orders cross-node writes: the higher
    /// `(revision, origin)` wins.
    pub origin: Option<String>,
    /// Per-param TTL (overrides server-wide TTL when set)
    pub ttl: Option<Ttl>,
}

/// Parameter metadata
#[derive(Debug, Clone)]
pub struct ParamMeta {
    pub unit: Option<String>,
    pub range: Option<(f64, f64)>,
    pub default: Option<Value>,
}

impl ParamState {
    /// Create a new param state
    pub fn new(value: Value, writer: String) -> Self {
        let now = current_timestamp();
        Self {
            value,
            revision: 1,
            writer,
            timestamp: now,
            last_accessed: now,
            strategy: ConflictStrategy::Lww,
            lock_holder: None,
            meta: None,
            origin: None,
            ttl: None,
        }
    }

    /// Create a new param state for a local write, minting its first revision
    /// from `cluster` when cluster revision mode is on. With `None` this is
    /// exactly [`new`](Self::new) (revision 1, no origin).
    pub fn new_local(value: Value, writer: String, cluster: Option<&ClusterRevisions>) -> Self {
        let mut state = Self::new(value, writer);
        if let Some(cluster) = cluster {
            state.revision = cluster.mint(0);
            state.origin = Some(cluster.origin().to_string());
        }
        state
    }

    /// Update the last_accessed timestamp
    pub fn touch(&mut self) {
        self.last_accessed = current_timestamp();
    }

    /// Create with specific strategy
    pub fn with_strategy(mut self, strategy: ConflictStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Create with metadata
    pub fn with_meta(mut self, meta: ParamMeta) -> Self {
        self.meta = Some(meta);
        self
    }

    /// Attempt to update the value
    ///
    /// Returns Ok(new_revision) if update was accepted,
    /// Err with reason if rejected.
    pub fn try_update(
        &mut self,
        new_value: Value,
        writer: &str,
        expected_revision: Option<u64>,
        request_lock: bool,
        release_lock: bool,
        ttl: Option<Ttl>,
    ) -> Result<u64, UpdateError> {
        self.try_update_local(
            new_value,
            writer,
            expected_revision,
            request_lock,
            release_lock,
            ttl,
            None,
        )
    }

    /// [`try_update`](Self::try_update) with an explicit revision mode.
    ///
    /// With `cluster` set, an accepted write mints a hybrid revision and stamps
    /// this node's origin (see [`ClusterRevisions`]). With `None` the revision
    /// is the plain counter, exactly as `try_update`. Every check (optimistic
    /// revision, lock, conflict strategy) is the same in both modes.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn try_update_local(
        &mut self,
        new_value: Value,
        writer: &str,
        expected_revision: Option<u64>,
        request_lock: bool,
        release_lock: bool,
        ttl: Option<Ttl>,
        cluster: Option<&ClusterRevisions>,
    ) -> Result<u64, UpdateError> {
        let timestamp = current_timestamp();

        // Check optimistic lock (if revision specified)
        if let Some(expected) = expected_revision {
            if expected != self.revision {
                return Err(UpdateError::RevisionConflict {
                    expected,
                    actual: self.revision,
                });
            }
        }

        // Check lock
        if let Some(ref holder) = self.lock_holder {
            if holder != writer && !release_lock {
                return Err(UpdateError::LockHeld {
                    holder: holder.clone(),
                });
            }
        }

        // Handle lock release
        if release_lock && self.lock_holder.as_deref() == Some(writer) {
            self.lock_holder = None;
        }

        // Apply conflict resolution
        let should_update = match self.strategy {
            ConflictStrategy::Lww => timestamp >= self.timestamp,
            ConflictStrategy::Max => {
                match (&new_value, &self.value) {
                    (Value::Float(new), Value::Float(old)) => new > old,
                    (Value::Int(new), Value::Int(old)) => new > old,
                    _ => true, // Fall back to LWW for non-numeric
                }
            }
            ConflictStrategy::Min => match (&new_value, &self.value) {
                (Value::Float(new), Value::Float(old)) => new < old,
                (Value::Int(new), Value::Int(old)) => new < old,
                _ => true,
            },
            ConflictStrategy::Lock => {
                self.lock_holder.is_none() || self.lock_holder.as_deref() == Some(writer)
            }
            ConflictStrategy::Merge => true, // App handles merge
        };

        if !should_update {
            return Err(UpdateError::ConflictRejected);
        }

        // Handle lock request
        if request_lock {
            if self.lock_holder.is_some() && self.lock_holder.as_deref() != Some(writer) {
                return Err(UpdateError::LockHeld {
                    holder: self.lock_holder.clone().unwrap(),
                });
            }
            self.lock_holder = Some(writer.to_string());
        }

        // Apply update
        self.value = new_value;
        match cluster {
            None => self.revision += 1,
            Some(cluster) => {
                self.revision = cluster.mint(self.revision);
                if self.origin.as_deref() != Some(cluster.origin()) {
                    self.origin = Some(cluster.origin().to_string());
                }
            }
        }
        // Reallocate the writer only when it actually changed. Real-time params
        // are updated repeatedly by the same writer, so the common case skips a
        // string allocation per update.
        if self.writer != writer {
            self.writer = writer.to_string();
        }
        self.timestamp = timestamp;
        self.last_accessed = timestamp;

        // Update per-param TTL if provided
        if let Some(t) = ttl {
            self.ttl = Some(t);
        }

        Ok(self.revision)
    }

    /// Apply a write that originated on another node and already resolved its
    /// conflict, lock, and optimistic-revision checks there.
    ///
    /// `revision` and `origin` are the remote write's revision and the id of the
    /// node that minted it. The write applies if and only if
    /// `(revision, origin)` is strictly greater than the local
    /// `(revision, origin)`, comparing revisions first and origins (as strings)
    /// only when the revisions are equal. A missing origin sorts below every
    /// present one. So:
    ///
    /// - a lower revision never applies, and the revision never goes backwards;
    /// - an equal revision from a higher origin applies, and from a lower
    ///   origin does not, so two nodes that minted the same revision both end
    ///   on the higher origin's value;
    /// - an equal revision from the same origin is a duplicate and does not
    ///   apply.
    ///
    /// Local optimistic-lock and lock-holder checks are intentionally bypassed
    /// (the origin enforced its own), and the local lock holder is left
    /// untouched. Returns whether the value changed.
    ///
    /// What this guarantees: once every node has received a given set of
    /// writes to an address, in any order and with any duplication, all of
    /// them hold the write with the highest `(revision, origin)`.
    ///
    /// What it does not guarantee:
    /// - a node that never receives a write (it has no interest in the
    ///   address, or the message was lost) holds no copy or a stale copy;
    /// - locks are per node and are not coordinated across nodes;
    /// - "highest revision" follows wall clocks in cluster revision mode (see
    ///   [`ClusterRevisions`]). If two nodes' clocks differ by more than the
    ///   time between their writes, the node with the faster clock wins even
    ///   when its write happened first.
    pub fn apply_remote(
        &mut self,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        if revision > MAX_REVISION || (revision, origin) <= (self.revision, self.origin.as_deref())
        {
            return false;
        }
        let now = current_timestamp();
        self.value = value;
        self.revision = revision;
        if self.origin.as_deref() != origin {
            self.origin = origin.map(str::to_string);
        }
        if self.writer != writer {
            self.writer = writer.to_string();
        }
        self.timestamp = now;
        self.last_accessed = now;
        if ttl.is_some() {
            self.ttl = ttl;
        }
        true
    }

    /// Check if value is within range (if specified)
    pub fn validate_range(&self, value: &Value) -> bool {
        if let Some(meta) = &self.meta {
            if let Some((min, max)) = meta.range {
                if let Some(v) = value.as_f64() {
                    return v >= min && v <= max;
                }
            }
        }
        true
    }
}

/// Errors that can occur during state updates
#[derive(Debug, Clone)]
pub enum UpdateError {
    RevisionConflict { expected: u64, actual: u64 },
    LockHeld { holder: String },
    ConflictRejected,
    OutOfRange,
    AtCapacity,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RevisionConflict { expected, actual } => {
                write!(
                    f,
                    "Revision conflict: expected {}, got {}",
                    expected, actual
                )
            }
            Self::LockHeld { holder } => {
                write!(f, "Parameter locked by {}", holder)
            }
            Self::ConflictRejected => {
                write!(f, "Update rejected by conflict strategy")
            }
            Self::OutOfRange => {
                write!(f, "Value out of allowed range")
            }
            Self::AtCapacity => {
                write!(f, "State store at capacity")
            }
        }
    }
}

impl std::error::Error for UpdateError {}

/// Error returned when state store is at capacity
#[derive(Debug, Clone)]
pub struct CapacityError;

impl std::fmt::Display for CapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "State store at capacity")
    }
}

impl std::error::Error for CapacityError {}

/// State store for multiple params
#[derive(Debug)]
pub struct StateStore {
    params: HashMap<Arc<str>, ParamState>,
    config: StateStoreConfig,
    /// Cluster revision mode. `None` (the default) mints 1, 2, 3 ...
    cluster: Option<ClusterRevisions>,
    usage: Usage,
}

impl Default for StateStore {
    fn default() -> Self {
        Self {
            params: HashMap::new(),
            config: StateStoreConfig::unlimited(), // Backwards compatible default
            cluster: None,
            usage: Usage::default(),
        }
    }
}

impl StateStore {
    /// Create a new state store with default (unlimited) config
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a new state store with the specified config
    pub fn with_config(config: StateStoreConfig) -> Self {
        let evicts = (config.max_params.is_some() || config.max_bytes.is_some())
            && config.eviction != EvictionStrategy::RejectNew;
        Self {
            params: HashMap::new(),
            config,
            cluster: None,
            usage: Usage::new(evicts),
        }
    }

    /// Switch cluster revision mode on (`Some`) or off (`None`). Off is the
    /// default. See [`ClusterRevisions`]. Meant to be set once, before the
    /// store takes writes; params already held keep their revisions and the
    /// next local write to each moves it onto the new scheme.
    pub fn set_cluster_revisions(&mut self, cluster: Option<ClusterRevisions>) {
        self.cluster = cluster;
    }

    /// The cluster revision mode in effect, if any.
    pub fn cluster_revisions(&self) -> Option<&ClusterRevisions> {
        self.cluster.as_ref()
    }

    /// Get the current configuration
    pub fn config(&self) -> &StateStoreConfig {
        &self.config
    }

    /// Get a param's current state (does not update last_accessed)
    pub fn get(&self, address: &str) -> Option<&ParamState> {
        self.params.get(address)
    }

    /// Get a param's current state and update last_accessed
    pub fn get_mut(&mut self, address: &str) -> Option<&mut ParamState> {
        let param = self.params.get_mut(address)?;
        param.touch();
        Some(param)
    }

    /// Get a param's current value (does not update last_accessed)
    pub fn get_value(&self, address: &str) -> Option<&Value> {
        self.params.get(address).map(|p| &p.value)
    }

    /// Get a param's current value and update last_accessed
    pub fn get_value_mut(&mut self, address: &str) -> Option<&Value> {
        let param = self.params.get_mut(address)?;
        param.touch();
        Some(&param.value)
    }

    /// Set a param value, creating if necessary
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        address: &str,
        value: Value,
        writer: &str,
        revision: Option<u64>,
        lock: bool,
        unlock: bool,
        ttl: Option<Ttl>,
    ) -> Result<u64, UpdateError> {
        if let Some(param) = self.params.get(address) {
            let held = param_bytes(address, param);
            let size = (held + value.approx_bytes()).saturating_sub(param.value.approx_bytes());
            if size > held {
                self.make_room(address, Some(held), size)?;
            }
            let param = self
                .params
                .get_mut(address)
                .expect("make_room never evicts the param it makes room for");
            let result = param.try_update_local(
                value,
                writer,
                revision,
                lock,
                unlock,
                ttl,
                self.cluster.as_ref(),
            );
            let after = param_bytes(address, param);
            self.usage.resize(address, held, after);
            result
        } else {
            let mut param = ParamState::new_local(value, writer.to_string(), self.cluster.as_ref());
            if lock {
                param.lock_holder = Some(writer.to_string());
            }
            param.ttl = ttl;
            let size = param_bytes(address, &param);
            self.make_room(address, None, size)?;
            let rev = param.revision;
            let key = self.eviction_key(&param);
            let address: Arc<str> = Arc::from(address);
            self.params.insert(Arc::clone(&address), param);
            self.track(address, size, key);
            Ok(rev)
        }
    }

    /// Apply a cross-node write (see [`ParamState::apply_remote`] for the
    /// ordering rule and what it does and does not guarantee).
    ///
    /// An existing param is updated only when the remote `(revision, origin)`
    /// is strictly greater than the local one. An absent param is created at
    /// `revision` with `origin` (subject to the same capacity and eviction
    /// policy as [`set`](Self::set)). Returns whether state changed.
    pub fn apply_remote(
        &mut self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        if !remote_revision_acceptable(revision) {
            return false;
        }
        if let Some(param) = self.params.get(address) {
            let held = param_bytes(address, param);
            let size = (held + value.approx_bytes()).saturating_sub(param.value.approx_bytes());
            if size > held && self.make_room(address, Some(held), size).is_err() {
                return false;
            }
            let param = self
                .params
                .get_mut(address)
                .expect("make_room never evicts the param it makes room for");
            let changed = param.apply_remote(value, revision, origin, writer, ttl);
            let after = param_bytes(address, param);
            self.usage.resize(address, held, after);
            changed
        } else {
            // The same capacity and eviction handling as set() for new params.
            let mut param = ParamState::new(value, writer.to_string());
            param.revision = revision;
            param.origin = origin.map(str::to_string);
            param.ttl = ttl;
            let size = param_bytes(address, &param);
            if self.make_room(address, None, size).is_err() {
                return false;
            }
            let key = self.eviction_key(&param);
            let address: Arc<str> = Arc::from(address);
            self.params.insert(Arc::clone(&address), param);
            self.track(address, size, key);
            true
        }
    }

    /// Remove params that haven't been accessed within the TTL
    /// Returns the number of params removed
    pub fn cleanup_stale(&mut self, ttl: Duration) -> usize {
        let now = current_timestamp();
        let global_ttl_micros = ttl.as_micros() as u64;

        let before = self.params.len();
        let usage = &mut self.usage;
        self.params.retain(|address, v| {
            let keep = match v.ttl {
                Some(Ttl::Never) => true,
                Some(Ttl::Sliding(secs)) => {
                    let cutoff = now.saturating_sub(secs as u64 * 1_000_000);
                    v.last_accessed >= cutoff
                }
                Some(Ttl::Absolute(secs)) => {
                    let expires_at = v.timestamp.saturating_add(secs as u64 * 1_000_000);
                    now < expires_at
                }
                None => {
                    let cutoff = now.saturating_sub(global_ttl_micros);
                    v.last_accessed >= cutoff
                }
            };
            if !keep {
                usage.remove(address, param_bytes(address, v));
            }
            keep
        });
        before - self.params.len()
    }

    /// Run cleanup using the configured TTL (if any)
    /// Returns the number of params removed
    pub fn cleanup_stale_with_config(&mut self) -> usize {
        if let Some(ttl) = self.config.param_ttl {
            self.cleanup_stale(ttl)
        } else {
            0
        }
    }

    /// Get all params matching a pattern. Reads only the addresses under
    /// the pattern's literal prefix (`/a/b/` of `/a/b/*/c`), so a pattern
    /// that starts with one costs its matches, not the whole store.
    pub fn get_matching(&self, pattern: &str) -> Vec<(&str, &ParamState)> {
        use crate::address::glob_match;

        let prefix = index::literal_prefix(pattern);
        if prefix.is_empty() {
            return self
                .params
                .iter()
                .filter(|(addr, _)| glob_match(pattern, addr))
                .map(|(addr, state)| (&**addr, state))
                .collect();
        }
        self.usage
            .index
            .under(prefix)
            .filter(|addr| glob_match(pattern, addr))
            .filter_map(|addr| self.params.get_key_value(&**addr))
            .map(|(addr, state)| (&**addr, state))
            .collect()
    }

    /// Get all params as a snapshot
    pub fn snapshot(&self) -> Vec<(&str, &ParamState)> {
        self.params.iter().map(|(k, v)| (&**k, v)).collect()
    }

    /// Number of params
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// Check if empty
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Remove a param
    pub fn remove(&mut self, address: &str) -> Option<ParamState> {
        let param = self.params.remove(address)?;
        self.usage.remove(address, param_bytes(address, &param));
        Some(param)
    }

    /// Clear all params
    pub fn clear(&mut self) {
        self.params.clear();
        self.usage.clear();
    }
}

/// Get current timestamp in microseconds
fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_update() {
        let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

        let result = state.try_update(Value::Float(0.75), "session2", None, false, false, None);

        assert!(result.is_ok());
        assert_eq!(state.revision, 2);
        assert_eq!(state.value, Value::Float(0.75));
        assert_eq!(state.writer, "session2");
    }

    #[test]
    fn test_revision_conflict() {
        let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

        let result = state.try_update(
            Value::Float(0.75),
            "session2",
            Some(999), // Wrong revision
            false,
            false,
            None,
        );

        assert!(matches!(result, Err(UpdateError::RevisionConflict { .. })));
    }

    #[test]
    fn test_locking() {
        let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());

        // Session 1 takes lock
        let result = state.try_update(
            Value::Float(0.6),
            "session1",
            None,
            true, // Request lock
            false,
            None,
        );
        assert!(result.is_ok());
        assert_eq!(state.lock_holder, Some("session1".to_string()));

        // Session 2 tries to update - should fail
        let result = state.try_update(Value::Float(0.7), "session2", None, false, false, None);
        assert!(matches!(result, Err(UpdateError::LockHeld { .. })));

        // Session 1 can still update
        let result = state.try_update(Value::Float(0.8), "session1", None, false, false, None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_max_strategy() {
        let mut state = ParamState::new(Value::Float(0.5), "session1".to_string())
            .with_strategy(ConflictStrategy::Max);

        // Higher value wins
        let result = state.try_update(Value::Float(0.8), "session2", None, false, false, None);
        assert!(result.is_ok());
        assert_eq!(state.value, Value::Float(0.8));

        // Lower value rejected
        let result = state.try_update(Value::Float(0.3), "session3", None, false, false, None);
        assert!(matches!(result, Err(UpdateError::ConflictRejected)));
        assert_eq!(state.value, Value::Float(0.8)); // Unchanged
    }

    #[test]
    fn test_state_store() {
        let mut store = StateStore::new();

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        store
            .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();
        store
            .set(
                "/other/c",
                Value::Float(3.0),
                "s1",
                None,
                false,
                false,
                None,
            )
            .unwrap();

        assert_eq!(store.len(), 3);

        let matching = store.get_matching("/test/*");
        assert_eq!(matching.len(), 2);
    }

    #[test]
    fn test_state_store_capacity_reject() {
        let config = StateStoreConfig {
            max_params: Some(2),
            max_bytes: None,
            param_ttl: None,
            eviction: EvictionStrategy::RejectNew,
        };
        let mut store = StateStore::with_config(config);

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        store
            .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();

        // Third should fail
        let result = store.set("/test/c", Value::Float(3.0), "s1", None, false, false, None);
        assert!(matches!(result, Err(UpdateError::AtCapacity)));
        assert_eq!(store.len(), 2);

        // Updating existing should still work
        store
            .set("/test/a", Value::Float(1.5), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(store.get_value("/test/a"), Some(&Value::Float(1.5)));
    }

    #[test]
    fn test_state_store_capacity_lru_eviction() {
        let config = StateStoreConfig {
            max_params: Some(2),
            max_bytes: None,
            param_ttl: None,
            eviction: EvictionStrategy::Lru,
        };
        let mut store = StateStore::with_config(config);

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
        store
            .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();

        // Access /test/a to make it more recent
        std::thread::sleep(std::time::Duration::from_millis(1));
        store.get_mut("/test/a");

        // Third should evict /test/b (least recently accessed)
        store
            .set("/test/c", Value::Float(3.0), "s1", None, false, false, None)
            .unwrap();

        assert_eq!(store.len(), 2);
        assert!(store.get("/test/a").is_some());
        assert!(store.get("/test/b").is_none()); // Evicted
        assert!(store.get("/test/c").is_some());
    }

    #[test]
    fn test_state_store_capacity_oldest_eviction() {
        let config = StateStoreConfig {
            max_params: Some(2),
            max_bytes: None,
            param_ttl: None,
            eviction: EvictionStrategy::OldestFirst,
        };
        let mut store = StateStore::with_config(config);

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
        store
            .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();

        // Third should evict /test/a (oldest)
        store
            .set("/test/c", Value::Float(3.0), "s1", None, false, false, None)
            .unwrap();

        assert_eq!(store.len(), 2);
        assert!(store.get("/test/a").is_none()); // Evicted
        assert!(store.get("/test/b").is_some());
        assert!(store.get("/test/c").is_some());
    }

    #[test]
    fn test_state_store_cleanup_stale() {
        let mut store = StateStore::new();

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        store
            .set("/test/b", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();

        // Sleep a bit, then access /test/a
        std::thread::sleep(std::time::Duration::from_millis(10));
        store.get_mut("/test/a");

        // Cleanup with a very short TTL - should remove /test/b but not /test/a
        let removed = store.cleanup_stale(Duration::from_millis(5));
        assert_eq!(removed, 1);
        assert!(store.get("/test/a").is_some());
        assert!(store.get("/test/b").is_none());
    }

    #[test]
    fn test_state_store_cleanup_stale_with_config() {
        let config = StateStoreConfig {
            max_params: None,
            max_bytes: None,
            param_ttl: Some(Duration::from_millis(5)),
            eviction: EvictionStrategy::Lru,
        };
        let mut store = StateStore::with_config(config);

        store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();

        // Immediate cleanup should remove nothing
        let removed = store.cleanup_stale_with_config();
        assert_eq!(removed, 0);

        // Wait and cleanup
        std::thread::sleep(std::time::Duration::from_millis(10));
        let removed = store.cleanup_stale_with_config();
        assert_eq!(removed, 1);
        assert!(store.is_empty());
    }

    #[test]
    fn test_last_accessed_tracking() {
        let mut state = ParamState::new(Value::Float(0.5), "session1".to_string());
        let initial_accessed = state.last_accessed;

        std::thread::sleep(std::time::Duration::from_millis(1));
        state.touch();

        assert!(state.last_accessed > initial_accessed);
    }

    #[test]
    fn apply_remote_adopts_strictly_newer_revision() {
        // Local first write yields revision 1.
        let mut state = ParamState::new(Value::Float(0.1), "local".to_string());
        assert_eq!(state.revision, 1);

        // A strictly newer remote revision is adopted verbatim (not incremented).
        assert!(state.apply_remote(Value::Float(0.9), 5, Some("pod-b"), "remote", None));
        assert_eq!(state.revision, 5);
        assert_eq!(state.value, Value::Float(0.9));
        assert_eq!(state.writer, "remote");
    }

    #[test]
    fn apply_remote_ignores_stale_or_equal_revision() {
        let mut state = ParamState::new(Value::Float(0.1), "local".to_string());
        state
            .try_update(Value::Float(0.2), "local", None, false, false, None)
            .unwrap();
        assert_eq!(state.revision, 2);

        // Equal revision: ignored (no overwrite, never goes backwards).
        assert!(!state.apply_remote(Value::Float(9.9), 2, None, "remote", None));
        assert_eq!(state.value, Value::Float(0.2));
        assert_eq!(state.revision, 2);

        // Older revision: ignored.
        assert!(!state.apply_remote(Value::Float(9.9), 1, Some("pod-z"), "remote", None));
        assert_eq!(state.value, Value::Float(0.2));
        assert_eq!(state.revision, 2);
    }

    #[test]
    fn apply_remote_bypasses_local_lock() {
        let mut state = ParamState::new(Value::Float(0.1), "owner".to_string());
        state.lock_holder = Some("owner".to_string());

        // A strictly newer remote write applies despite the local lock, and
        // leaves the local lock holder untouched (locks are not cross-node).
        assert!(state.apply_remote(Value::Float(0.5), 7, Some("pod-b"), "remote", None));
        assert_eq!(state.value, Value::Float(0.5));
        assert_eq!(state.lock_holder.as_deref(), Some("owner"));
    }

    #[test]
    fn store_apply_remote_creates_absent_param_at_revision() {
        let mut store = StateStore::new();
        assert!(store.apply_remote("/r/x", Value::Int(3), 4, Some("pod-b"), "remote", None));
        let state = store.get("/r/x").unwrap();
        assert_eq!(state.revision, 4);
        assert_eq!(state.value, Value::Int(3));

        // A stale remote write to an existing param is rejected.
        assert!(!store.apply_remote("/r/x", Value::Int(99), 2, None, "remote", None));
        assert_eq!(store.get("/r/x").unwrap().value, Value::Int(3));
    }

    // Cluster revision mode

    /// A clock the test steps by hand.
    fn manual_clock(start: u64) -> (Arc<std::sync::atomic::AtomicU64>, RevisionClockFn) {
        let now = Arc::new(std::sync::atomic::AtomicU64::new(start));
        let handle = Arc::clone(&now);
        let clock: RevisionClockFn =
            Arc::new(move || handle.load(std::sync::atomic::Ordering::SeqCst));
        (now, clock)
    }

    fn cluster_store(origin: &str, start: u64) -> (Arc<std::sync::atomic::AtomicU64>, StateStore) {
        let (now, clock) = manual_clock(start);
        let mut store = StateStore::new();
        store.set_cluster_revisions(Some(ClusterRevisions::with_clock(origin, clock)));
        (now, store)
    }

    fn set(store: &mut StateStore, address: &str, value: i64) -> u64 {
        store
            .set(address, Value::Int(value), "s1", None, false, false, None)
            .unwrap()
    }

    #[test]
    fn default_mode_mints_one_two_three_and_no_origin() {
        let mut store = StateStore::new();
        assert!(store.cluster_revisions().is_none());
        assert_eq!(set(&mut store, "/d/x", 1), 1);
        assert_eq!(set(&mut store, "/d/x", 2), 2);
        assert_eq!(set(&mut store, "/d/x", 3), 3);
        assert_eq!(store.get("/d/x").unwrap().origin, None);
    }

    #[test]
    fn cluster_mint_follows_the_wall_clock_for_a_new_param() {
        let (_now, mut store) = cluster_store("pod-a", 1_700_000_000_000_000);
        assert_eq!(set(&mut store, "/c/x", 1), 1_700_000_000_000_000);
        let state = store.get("/c/x").unwrap();
        assert_eq!(state.revision, 1_700_000_000_000_000);
        assert_eq!(state.origin.as_deref(), Some("pod-a"));
    }

    #[test]
    fn cluster_mint_is_strictly_monotonic_when_the_clock_stands_still_or_steps_back() {
        let (now, mut store) = cluster_store("pod-a", 1_000);
        assert_eq!(set(&mut store, "/c/x", 1), 1_000);
        // Same instant: still strictly forward.
        assert_eq!(set(&mut store, "/c/x", 2), 1_001);
        // The clock steps back: the revision does not.
        now.store(10, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(set(&mut store, "/c/x", 3), 1_002);
        // The clock moves ahead: the revision jumps to it.
        now.store(5_000, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(set(&mut store, "/c/x", 4), 5_000);
    }

    #[test]
    fn cluster_mint_respects_a_higher_stored_revision() {
        // A remote node with a faster clock wrote revision 9_000. This node's
        // clock says 1_000; its next write must still land above 9_000.
        let (_now, mut store) = cluster_store("pod-a", 1_000);
        assert!(store.apply_remote("/c/x", Value::Int(7), 9_000, Some("pod-b"), "remote", None));
        assert_eq!(set(&mut store, "/c/x", 8), 9_001);
        let state = store.get("/c/x").unwrap();
        assert_eq!(
            state.origin.as_deref(),
            Some("pod-a"),
            "local write restamps the origin"
        );
    }

    #[test]
    fn cluster_mode_keeps_optimistic_locking() {
        let (_now, mut store) = cluster_store("pod-a", 1_000);
        let rev = set(&mut store, "/c/x", 1);
        // A stale expected revision is refused.
        let stale = store.set(
            "/c/x",
            Value::Int(2),
            "s1",
            Some(rev - 1),
            false,
            false,
            None,
        );
        assert!(matches!(stale, Err(UpdateError::RevisionConflict { .. })));
        // The observed revision is accepted.
        let next = store
            .set("/c/x", Value::Int(2), "s1", Some(rev), false, false, None)
            .unwrap();
        assert_eq!(next, rev + 1);
    }

    #[test]
    fn a_node_with_no_history_outranks_a_long_local_history_elsewhere() {
        // Pod A wrote fifty times; pod B has never seen the address.
        let (now_a, mut a) = cluster_store("pod-a", 1_000_000);
        let mut last = 0;
        for i in 0..50 {
            now_a.fetch_add(10, std::sync::atomic::Ordering::SeqCst);
            last = set(&mut a, "/m/x", i);
        }
        let (_now_b, mut b) = cluster_store("pod-b", 1_000_000 + 10_000);
        let rev_b = set(&mut b, "/m/x", 999);
        assert!(rev_b > last, "B's first write must outrank A's fiftieth");
        assert!(a.apply_remote(
            "/m/x",
            Value::Int(999),
            rev_b,
            Some("pod-b"),
            "remote",
            None
        ));
        assert_eq!(a.get("/m/x").unwrap().value, Value::Int(999));
    }

    #[test]
    fn apply_remote_breaks_an_equal_revision_tie_by_origin() {
        let (_now, mut a) = cluster_store("pod-a", 500);
        let (_now, mut b) = cluster_store("pod-b", 500);
        assert_eq!(set(&mut a, "/t/x", 1), 500);
        assert_eq!(set(&mut b, "/t/x", 2), 500);

        // Each receives the other's write. The higher origin wins on both.
        assert!(a.apply_remote("/t/x", Value::Int(2), 500, Some("pod-b"), "remote", None));
        assert!(!b.apply_remote("/t/x", Value::Int(1), 500, Some("pod-a"), "remote", None));
        for store in [&a, &b] {
            let state = store.get("/t/x").unwrap();
            assert_eq!(state.value, Value::Int(2));
            assert_eq!(state.revision, 500);
            assert_eq!(state.origin.as_deref(), Some("pod-b"));
        }
    }

    /// One hostile or buggy frame at u64::MAX used to be applied everywhere,
    /// after which every local mint saturated at u64::MAX and ordering fell to
    /// the origin alone: a pod whose id sorted lower kept its own writes while
    /// every other pod rejected them, so the address diverged for good.
    #[test]
    fn a_revision_above_the_ceiling_is_rejected_and_pods_keep_converging() {
        let (_now, mut a) = cluster_store("pod-a", 500);
        let (_now, mut z) = cluster_store("pod-z", 500);
        for store in [&mut a, &mut z] {
            assert!(!store.apply_remote(
                "/t/x",
                Value::Int(9),
                u64::MAX,
                Some("pod-m"),
                "remote",
                None
            ));
            assert!(!store.apply_remote(
                "/t/x",
                Value::Int(9),
                MAX_REVISION + 1,
                Some("pod-m"),
                "remote",
                None
            ));
            assert!(store.get("/t/x").is_none(), "nothing was created");
        }

        let rev = set(&mut a, "/t/x", 1);
        assert!(rev <= MAX_REVISION);
        assert!(z.apply_remote("/t/x", Value::Int(1), rev, Some("pod-a"), "remote", None));
        assert_eq!(z.get("/t/x").unwrap().value, Value::Int(1));

        let mut state = ParamState::new(Value::Int(1), "w".to_string());
        assert!(!state.apply_remote(Value::Int(2), u64::MAX, Some("pod-m"), "remote", None));
        assert_eq!(state.value, Value::Int(1));
    }

    #[test]
    fn mint_never_exceeds_the_ceiling() {
        let cluster = ClusterRevisions::with_clock("pod-a", Arc::new(|| u64::MAX - 5));
        assert_eq!(cluster.mint(0), MAX_REVISION);
        assert_eq!(cluster.mint(u64::MAX), MAX_REVISION);
        let real = ClusterRevisions::new("pod-a");
        let minted = real.mint(0);
        assert!(minted > 1_700_000_000_000_000 && minted < MAX_REVISION);
    }

    #[test]
    fn apply_remote_equal_revision_and_origin_is_a_duplicate() {
        let mut state = ParamState::new(Value::Int(1), "w".to_string());
        assert!(state.apply_remote(Value::Int(2), 9, Some("pod-b"), "remote", None));
        // The same write again, even carrying a different value, is a no-op.
        assert!(!state.apply_remote(Value::Int(3), 9, Some("pod-b"), "remote", None));
        assert_eq!(state.value, Value::Int(2));
        assert_eq!(state.revision, 9);
    }

    #[test]
    fn apply_remote_lower_revision_loses_whatever_its_origin() {
        let mut state = ParamState::new(Value::Int(1), "w".to_string());
        assert!(state.apply_remote(Value::Int(2), 9, Some("pod-a"), "remote", None));
        assert!(!state.apply_remote(Value::Int(3), 8, Some("pod-z"), "remote", None));
        assert_eq!(state.value, Value::Int(2));
        assert_eq!(state.origin.as_deref(), Some("pod-a"));
    }

    #[test]
    fn apply_remote_missing_local_origin_sorts_lowest() {
        // A param written before cluster mode has no origin. An equal revision
        // that carries one wins; one that carries none is a duplicate.
        let mut state = ParamState::new(Value::Int(1), "w".to_string());
        assert_eq!((state.revision, state.origin.clone()), (1, None));
        assert!(!state.apply_remote(Value::Int(5), 1, None, "remote", None));
        assert!(state.apply_remote(Value::Int(2), 1, Some("pod-a"), "remote", None));
        assert_eq!(state.value, Value::Int(2));
        assert_eq!(state.origin.as_deref(), Some("pod-a"));
    }

    #[test]
    fn apply_remote_tiebreak_leaves_the_lock_holder_untouched() {
        let (_now, mut store) = cluster_store("pod-a", 500);
        store
            .set("/l/x", Value::Int(1), "owner", None, true, false, None)
            .unwrap();
        // Equal revision, higher origin: applies, and the lock stays.
        assert!(store.apply_remote("/l/x", Value::Int(2), 500, Some("pod-b"), "remote", None));
        let state = store.get("/l/x").unwrap();
        assert_eq!(state.value, Value::Int(2));
        assert_eq!(state.lock_holder.as_deref(), Some("owner"));
        // Equal revision, lower origin: does not apply, and the lock stays.
        assert!(!store.apply_remote("/l/x", Value::Int(3), 500, Some("pod-a"), "remote", None));
        assert_eq!(
            store.get("/l/x").unwrap().lock_holder.as_deref(),
            Some("owner")
        );
    }

    #[test]
    fn store_apply_remote_records_the_origin_of_a_new_param() {
        let mut store = StateStore::new();
        assert!(store.apply_remote("/n/x", Value::Int(1), 7, Some("pod-b"), "remote", None));
        assert_eq!(store.get("/n/x").unwrap().origin.as_deref(), Some("pod-b"));
    }
}
