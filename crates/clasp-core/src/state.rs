//! State management for Clasp params
//!
//! Provides conflict resolution and revision tracking for stateful parameters.

use crate::{ConflictStrategy, Ttl, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod index;
mod locks;
mod retain;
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

        // Only the holder writes a locked param, and only the holder's
        // `release_lock` releases it.
        if let Some(ref holder) = self.lock_holder {
            if holder != writer {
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
mod tests;
