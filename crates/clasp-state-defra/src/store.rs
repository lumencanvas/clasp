//! Write-through state store backed by DefraDB.
//!
//! The hot path (`get`, `set`) operates on a local DashMap cache and completes
//! synchronously in sub-100us. Writes are queued to a bounded, coalescing
//! write-back queue and flushed to DefraDB by a background worker task. A
//! separate sync task can poll DefraDB for remote changes (from P2P peers).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clasp_core::state::{ClusterRevisions, ParamState, UpdateError};
use clasp_core::{Ttl, Value};
use clasp_journal_defra::DefraClient;
use dashmap::mapref::entry::Entry;
use dashmap::DashMap;
use serde_json::json;
use tracing::{debug, error, trace, warn};

use crate::convert::{defra_to_param, param_to_defra};
use crate::error::{DefraStateError, Result};
use crate::schema::CLASP_PARAM_SCHEMA;
use crate::write_queue::{CoalescingWriteQueue, WriteOp};

/// Configuration for the DefraDB state store.
#[derive(Debug, Clone)]
pub struct DefraStateConfig {
    /// Maximum cache size (params evicted from cache, not from DefraDB).
    pub max_cache_size: Option<usize>,
    /// How often to sync from DefraDB (catch remote changes).
    pub sync_interval: Duration,
    /// Whether to load all state from DefraDB on startup.
    pub preload: bool,
    /// Maximum number of write ops to batch in a single flush.
    pub write_batch_size: usize,
    /// Maximum number of distinct addresses held in the write-back queue before
    /// the oldest pending write is evicted. Writes coalesce per address, so the
    /// queue is normally bounded by the live address count well below this; the
    /// cap is a backstop against a flood of distinct addresses while DefraDB is
    /// slow or unreachable. Trades guaranteed durability of evicted
    /// intermediates for bounded memory.
    pub max_pending_writes: usize,
}

impl Default for DefraStateConfig {
    fn default() -> Self {
        Self {
            max_cache_size: Some(10_000),
            sync_interval: Duration::from_secs(5),
            preload: true,
            write_batch_size: 100,
            max_pending_writes: 100_000,
        }
    }
}

/// Cache hit/miss statistics.
#[derive(Debug, Clone)]
pub struct CacheStats {
    /// Number of parameters currently held in the in-memory cache.
    pub cached_params: usize,
    /// Number of write operations queued but not yet flushed to DefraDB.
    pub pending_writes: usize,
    /// Total number of cache hits since startup.
    pub cache_hits: u64,
    /// Total number of cache misses since startup.
    pub cache_misses: u64,
    /// Total write-back pushes that coalesced onto a pending op for the same
    /// address since startup.
    pub write_coalesced: u64,
    /// Total pending write-back ops evicted at the queue capacity cap since
    /// startup.
    pub write_evicted: u64,
}

/// A DefraDB-backed state store with an in-memory write-through cache.
///
/// Reads hit the DashMap cache first (sub-100us). Writes update the cache
/// immediately and queue an async flush to DefraDB. A background sync task
/// pulls remote changes from DefraDB peers.
pub struct DefraStateStore {
    /// In-memory cache for hot path, shared with the background sync task via
    /// `Arc` so poll-synced remote changes land in the live map the store reads
    /// (not a disconnected copy).
    cache: Arc<DashMap<String, ParamState>>,
    /// DefraDB client for persistence.
    client: DefraClient,
    /// Bounded, coalescing write-back queue drained by the background worker.
    write_queue: Arc<CoalescingWriteQueue>,
    /// Guards `start_writer` against spawning more than one worker.
    writer_started: AtomicBool,
    /// Guards `start_sync` against spawning more than one poll-sync task.
    sync_started: AtomicBool,
    /// Configuration.
    config: DefraStateConfig,
    /// Cluster revision mode. `None` (the default) mints 1, 2, 3 ... per
    /// param. Set once before serving, read on every local write.
    cluster: RwLock<Option<ClusterRevisions>>,
    /// Stats counters.
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
}

impl DefraStateStore {
    /// Create a new store, provision the schema, and optionally preload state.
    pub async fn new(defra_url: &str, config: DefraStateConfig) -> Result<Self> {
        let client = DefraClient::new(defra_url);

        // Provision schema (idempotent)
        client
            .add_schema(CLASP_PARAM_SCHEMA)
            .await
            .map_err(|e| DefraStateError::Schema(e.to_string()))?;

        let store = Self {
            cache: Arc::new(DashMap::new()),
            client,
            write_queue: Arc::new(CoalescingWriteQueue::new(config.max_pending_writes)),
            writer_started: AtomicBool::new(false),
            sync_started: AtomicBool::new(false),
            config: config.clone(),
            cluster: RwLock::new(None),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
        };

        if config.preload {
            if let Err(e) = store.load_from_defra().await {
                warn!(error = %e, "Failed to preload state from DefraDB (starting with empty cache)");
            }
        }

        Ok(store)
    }

    /// Switch cluster revision mode on: from now on a local write mints
    /// `max(current_revision + 1, wall clock in microseconds)` and is stamped
    /// with the node's origin id, instead of the plain 1, 2, 3 counter. See
    /// [`ClusterRevisions`]. Its origin also conditions the write-back: a
    /// stamped write does not replace a durable row holding a higher
    /// `(revision, origin)`. Off by default.
    pub fn set_cluster_revisions(&self, cluster: ClusterRevisions) {
        *self.cluster.write().unwrap_or_else(|e| e.into_inner()) = Some(cluster);
    }

    /// Start the background write-through worker.
    ///
    /// Drains the coalescing write-back queue oldest-first and batches the ops
    /// into DefraDB mutations. Returns a JoinHandle for the worker task.
    ///
    /// This must only be called once. Subsequent calls return a task that
    /// completes immediately.
    pub fn start_writer(&self) -> tokio::task::JoinHandle<()> {
        // Only one worker may drain the queue; later calls are no-ops.
        if self.writer_started.swap(true, Ordering::SeqCst) {
            return tokio::spawn(async {});
        }

        let client = DefraClient::new(self.client.base_url());
        let batch_size = self.config.write_batch_size;
        let queue = Arc::clone(&self.write_queue);

        tokio::spawn(async move {
            loop {
                // Drain everything currently queued, oldest first, in batches.
                loop {
                    let batch = queue.drain(batch_size);
                    if batch.is_empty() {
                        break;
                    }
                    for op in batch {
                        match op {
                            WriteOp::Set { address, state } => {
                                let doc = param_to_defra(&address, &state);
                                let mutation = format!(
                                    r#"mutation {{
                                    add_ClaspParam(input: {{
                                        address: {address}
                                        value: {value}
                                        valueType: {value_type}
                                        revision: {revision}
                                        writer: {writer}
                                        timestamp: {timestamp}
                                        lastAccessed: {last_accessed}
                                        strategy: {strategy}
                                        lockHolder: {lock_holder}
                                        origin: {origin}
                                        ttlMode: {ttl_mode}
                                        ttlSecs: {ttl_secs}
                                    }}) {{
                                        _docID
                                    }}
                                }}"#,
                                    address = json!(doc["address"]),
                                    value = json!(doc["value"]),
                                    value_type = json!(doc["valueType"]),
                                    revision = doc["revision"],
                                    writer = json!(doc["writer"]),
                                    timestamp = doc["timestamp"],
                                    last_accessed = doc["lastAccessed"],
                                    strategy = json!(doc["strategy"]),
                                    lock_holder = json!(doc["lockHolder"]),
                                    origin = json!(doc["origin"]),
                                    ttl_mode = json!(doc["ttlMode"]),
                                    ttl_secs = doc["ttlSecs"],
                                );

                                // Try upsert: first try to find existing doc, then create or update
                                if let Err(e) = upsert_param(&client, &address, &doc).await {
                                    error!(address = %address, error = %e, "Failed to write param to DefraDB");
                                } else {
                                    trace!(address = %address, "Flushed param to DefraDB");
                                }
                                // Suppress unused variable warning -- we build the mutation string
                                // for documentation but use the upsert helper instead.
                                let _ = mutation;
                            }
                            WriteOp::Delete { address } => {
                                if let Err(e) = delete_param(&client, &address).await {
                                    error!(address = %address, error = %e, "Failed to delete param from DefraDB");
                                } else {
                                    trace!(address = %address, "Deleted param from DefraDB");
                                }
                            }
                        }
                    }
                }

                // Nothing left to drain. Exit if closed, otherwise wait for the
                // next push. A push that raced ahead stored a permit, so this
                // does not miss a wake-up.
                if queue.is_closed() && queue.pending_len() == 0 {
                    break;
                }
                queue.notified().await;
            }

            debug!("Write-through worker shut down");
        })
    }

    /// Start the background sync worker that pulls remote changes from DefraDB.
    ///
    /// Returns a JoinHandle for the sync task. The task runs until `shutdown`
    /// signals true or all of its senders are dropped (so the owner can stop it
    /// by dropping the channel).
    ///
    /// This must only be called once. Subsequent calls return a task that
    /// completes immediately.
    ///
    /// The task shares the store's live cache through `Arc`, so a remote change
    /// whose revision is newer than the local one is merged into the same map
    /// the store serves reads from. This is the durable healing path for live
    /// cross-node convergence: the signal bus propagates Param changes
    /// immediately and best-effort, and this catches anything a bus message
    /// missed on the next interval.
    ///
    /// Cost: each tick pulls every `ClaspParam` row and revision-checks it. That
    /// is O(all params) per `sync_interval`; a revision watermark filter is the
    /// future optimization for large stores.
    pub fn start_sync(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        // Only one poll-sync task may run; later calls are no-ops.
        if self.sync_started.swap(true, Ordering::SeqCst) {
            return tokio::spawn(async {});
        }

        let client = DefraClient::new(self.client.base_url());
        let interval = self.config.sync_interval;
        let max_cache_size = self.config.max_cache_size;
        let cache = Arc::clone(&self.cache);

        tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Log a sync failure once per failure streak (warn on the first,
            // debug while it persists) instead of spamming every interval.
            let mut sync_failing = false;

            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    changed = shutdown.changed() => {
                        // Stop on an explicit true or when the sender is dropped
                        // (changed() then errors), so the owner can end the task
                        // either way.
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                }

                // Query all params from DefraDB, but race the query against
                // shutdown so a slow or hung DefraDB does not delay stopping.
                let query = r#"{ ClaspParam { address revision value valueType writer timestamp lastAccessed strategy lockHolder origin ttlMode ttlSecs } }"#;
                let result = tokio::select! {
                    biased;
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                        continue;
                    }
                    res = client.graphql(query, None) => res,
                };
                match result {
                    Ok(data) => {
                        if sync_failing {
                            debug!("DefraDB sync recovered");
                            sync_failing = false;
                        }
                        if let Some(docs) = data.get("ClaspParam").and_then(|v| v.as_array()) {
                            for doc in docs {
                                match defra_to_param(doc) {
                                    Ok((addr, remote_state)) => {
                                        merge_synced_param(
                                            &cache,
                                            max_cache_size,
                                            addr,
                                            remote_state,
                                        );
                                    }
                                    Err(e) => {
                                        warn!(error = %e, "Failed to convert DefraDB doc to ParamState");
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if !sync_failing {
                            warn!(error = %e, "DefraDB sync failing");
                            sync_failing = true;
                        } else {
                            debug!(error = %e, "DefraDB sync still failing");
                        }
                    }
                }
            }

            debug!("Sync worker shut down");
        })
    }

    /// Apply a cross-node write to the cache. It applies if and only if the
    /// remote `(revision, origin)` is strictly greater than the cached pair
    /// (see `clasp_core::state::ParamState::apply_remote`): a higher revision
    /// wins, an equal revision goes to the higher origin, and an equal pair is
    /// a duplicate.
    ///
    /// Guaranteed: once every node has received a write, all hold the write
    /// with the highest `(revision, origin)`. Not guaranteed: a node that is
    /// never sent the write stays without it (until poll-sync brings the
    /// durable row in); locks are not coordinated across nodes; and revisions
    /// follow wall clocks, so with skew larger than the gap between two writes
    /// the node with the faster clock wins.
    ///
    /// The check and the write happen under the cache entry's lock, for an
    /// absent address as well, so a local SET racing this call is ordered
    /// against it and never silently overwritten.
    ///
    /// This updates only the cache; DefraDB is not written. The origin pod
    /// persists the authoritative value to the shared backend. The bus carries
    /// this write so a subscriber on this pod sees it immediately and does not
    /// wait for the next poll-sync interval. Returns whether the cache changed.
    pub fn apply_remote(
        &self,
        address: &str,
        value: Value,
        revision: u64,
        origin: Option<&str>,
        writer: &str,
        ttl: Option<Ttl>,
    ) -> bool {
        if !clasp_core::state::remote_revision_acceptable(revision) {
            return false;
        }
        // Existing param: one shard lookup, no key allocation.
        if let Some(mut entry) = self.cache.get_mut(address) {
            return entry
                .value_mut()
                .apply_remote(value, revision, origin, writer, ttl);
        }
        self.make_room_for_new_param();
        // The entry holds the shard lock across the check and the insert, so a
        // param created in between by a concurrent writer is merged, not
        // replaced.
        match self.cache.entry(address.to_string()) {
            Entry::Occupied(mut occupied) => occupied
                .get_mut()
                .apply_remote(value, revision, origin, writer, ttl),
            Entry::Vacant(vacant) => {
                let mut state = ParamState::new(value, writer.to_string());
                state.revision = revision;
                state.origin = origin.map(str::to_string);
                state.ttl = ttl;
                vacant.insert(state);
                true
            }
        }
    }

    /// Evict one param if the cache is at its cap. Called before taking a
    /// cache entry for a new param, never while holding one: eviction scans
    /// the whole map and would deadlock against a held shard lock.
    fn make_room_for_new_param(&self) {
        if let Some(max) = self.config.max_cache_size {
            if self.cache.len() >= max {
                self.evict_lru();
            }
        }
    }

    /// Get a parameter value (cache-first, returns None on miss).
    ///
    /// This is the hot path -- purely synchronous DashMap lookup.
    pub fn get(&self, address: &str) -> Option<Value> {
        match self.cache.get(address) {
            Some(entry) => {
                self.cache_hits.fetch_add(1, Ordering::Relaxed);
                Some(entry.value.clone())
            }
            None => {
                self.cache_misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Get full parameter state (cache-first).
    pub fn get_state(&self, address: &str) -> Option<ParamState> {
        match self.cache.get(address) {
            Some(entry) => {
                self.cache_hits.fetch_add(1, Ordering::Relaxed);
                Some(entry.value().clone())
            }
            None => {
                self.cache_misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Get a parameter value, falling back to DefraDB on cache miss.
    ///
    /// Use this when latency is acceptable and you need to check persistence.
    pub async fn get_or_fetch(&self, address: &str) -> Result<Option<Value>> {
        // Check cache first
        if let Some(entry) = self.cache.get(address) {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(entry.value.clone()));
        }

        self.cache_misses.fetch_add(1, Ordering::Relaxed);

        // Query DefraDB
        let query = format!(
            r#"{{ ClaspParam(filter: {{ address: {{ _eq: {addr} }} }}) {{ address revision value valueType writer timestamp lastAccessed strategy lockHolder origin ttlMode ttlSecs }} }}"#,
            addr = json!(address),
        );

        let data = self
            .client
            .graphql(&query, None)
            .await
            .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;

        if let Some(docs) = data.get("ClaspParam").and_then(|v| v.as_array()) {
            if let Some(doc) = docs.first() {
                let (addr, state) = defra_to_param(doc)?;
                let value = state.value.clone();
                self.cache.insert(addr, state);
                return Ok(Some(value));
            }
        }

        Ok(None)
    }

    /// Set a parameter value. Updates cache immediately and queues a DefraDB write.
    ///
    /// Returns Ok(new_revision) on success.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &self,
        address: &str,
        value: Value,
        writer: &str,
        revision: Option<u64>,
        lock: bool,
        unlock: bool,
        ttl: Option<Ttl>,
    ) -> std::result::Result<u64, UpdateError> {
        let cluster = self.cluster.read().unwrap_or_else(|e| e.into_inner());
        let cluster = cluster.as_ref();
        let new_rev = if let Some(mut entry) = self.cache.get_mut(address) {
            entry
                .value_mut()
                .try_update_local(value, writer, revision, lock, unlock, ttl, cluster)?
        } else {
            // Check capacity before creating new param
            self.make_room_for_new_param();

            // Take the entry so a param created since the lookup above (by a
            // concurrent SET or a remote apply) is updated, not replaced.
            match self.cache.entry(address.to_string()) {
                Entry::Occupied(mut occupied) => occupied
                    .get_mut()
                    .try_update_local(value, writer, revision, lock, unlock, ttl, cluster)?,
                Entry::Vacant(vacant) => {
                    let mut state = ParamState::new_local(value, writer.to_string(), cluster);
                    if lock {
                        state.lock_holder = Some(writer.to_string());
                    }
                    state.ttl = ttl;
                    let rev = state.revision;
                    vacant.insert(state);
                    rev
                }
            }
        };

        // Queue async write-through
        if let Some(state) = self.cache.get(address) {
            self.write_queue.push(WriteOp::Set {
                address: address.to_string(),
                state: state.value().clone(),
            });
        }

        Ok(new_rev)
    }

    /// Get all params matching a glob pattern.
    pub fn get_matching(&self, pattern: &str) -> Vec<(String, ParamState)> {
        self.cache
            .iter()
            .filter(|entry| clasp_core::address::glob_match(pattern, entry.key()))
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect()
    }

    /// Remove a parameter from the cache and queue a DefraDB deletion.
    pub fn remove(&self, address: &str) -> Option<ParamState> {
        let removed = self.cache.remove(address).map(|(_, v)| v);
        if removed.is_some() {
            self.write_queue.push(WriteOp::Delete {
                address: address.to_string(),
            });
        }
        removed
    }

    /// Load all state from DefraDB into the cache.
    ///
    /// Returns the number of params loaded.
    pub async fn load_from_defra(&self) -> Result<usize> {
        let query = r#"{ ClaspParam { address revision value valueType writer timestamp lastAccessed strategy lockHolder origin ttlMode ttlSecs } }"#;

        let data = self
            .client
            .graphql(query, None)
            .await
            .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;

        let mut count = 0;
        if let Some(docs) = data.get("ClaspParam").and_then(|v| v.as_array()) {
            for doc in docs {
                match defra_to_param(doc) {
                    Ok((addr, state)) => {
                        self.cache.insert(addr, state);
                        count += 1;
                    }
                    Err(e) => {
                        warn!(error = %e, "Skipping invalid DefraDB param during load");
                    }
                }
            }
        }

        debug!(count = count, "Loaded params from DefraDB");
        Ok(count)
    }

    /// Best-effort flush hint for pending writes.
    ///
    /// The background writer task owns the queue drain, so this does not drain
    /// it directly; it yields to give the writer a chance to make progress.
    /// Callers needing a hard durability barrier should await the writer task.
    pub async fn flush(&self) -> Result<()> {
        // The write-back queue is drained by the writer task, not here. Yield so
        // that task can run and flush pending ops.
        tokio::task::yield_now().await;
        Ok(())
    }

    /// Get cache statistics.
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            cached_params: self.cache.len(),
            pending_writes: self.write_queue.pending_len(),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            write_coalesced: self.write_queue.coalesced_count(),
            write_evicted: self.write_queue.evicted_count(),
        }
    }

    /// Number of cached params.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// Check if cache is empty.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// Clear the in-memory cache. Does NOT delete from DefraDB.
    pub fn clear_cache(&self) {
        self.cache.clear();
        self.cache_hits.store(0, Ordering::Relaxed);
        self.cache_misses.store(0, Ordering::Relaxed);
    }

    /// Remove expired params from cache and queue DefraDB deletions.
    ///
    /// Respects per-param TTL modes (Sliding, Absolute, Never). Params
    /// without a per-param TTL are checked against the provided global TTL.
    ///
    /// Returns the number of params removed.
    pub fn cleanup_stale(&self, ttl: Duration) -> usize {
        let now = current_timestamp();
        let global_ttl_micros = ttl.as_micros() as u64;
        let mut removed = 0;

        // Collect keys to remove (cannot mutate DashMap while iterating)
        let expired: Vec<String> = self
            .cache
            .iter()
            .filter(|entry| {
                let v = entry.value();
                match v.ttl {
                    Some(Ttl::Never) => false,
                    Some(Ttl::Sliding(secs)) => {
                        let cutoff = now.saturating_sub(secs as u64 * 1_000_000);
                        v.last_accessed < cutoff
                    }
                    Some(Ttl::Absolute(secs)) => {
                        let expires_at = v.timestamp.saturating_add(secs as u64 * 1_000_000);
                        now >= expires_at
                    }
                    None => {
                        let cutoff = now.saturating_sub(global_ttl_micros);
                        v.last_accessed < cutoff
                    }
                }
            })
            .map(|entry| entry.key().clone())
            .collect();

        for key in expired {
            if self.cache.remove(&key).is_some() {
                self.write_queue.push(WriteOp::Delete { address: key });
                removed += 1;
            }
        }

        removed
    }

    /// Evict the least recently accessed param from cache.
    fn evict_lru(&self) {
        // Note: we do NOT delete from DefraDB on cache eviction. The param
        // persists in DefraDB and can be re-fetched.
        evict_lru_from(&self.cache);
    }
}

impl Drop for DefraStateStore {
    /// Signal the write-back worker to drain remaining ops and exit. The worker
    /// holds its own `Arc` to the queue, so dropping the store no longer closes
    /// it implicitly the way dropping the old channel sender did; close it here
    /// to avoid leaking the worker task.
    fn drop(&mut self) {
        self.write_queue.close();
    }
}

/// Merge a poll-synced remote param into the shared cache, by the same rule as
/// the bus apply path: the durable row replaces the cached param only when its
/// `(revision, origin)` is strictly greater. The check and the write happen
/// under the cache entry's lock, so a concurrent newer write (a local SET or a
/// bus apply_remote) is not clobbered by an older snapshot, whether the param
/// already existed or is created here, and the local lock state is preserved.
/// An absent param is created from the full remote row, honoring the cache
/// capacity bound (the same eviction `set` and `apply_remote` apply).
fn merge_synced_param(
    cache: &DashMap<String, ParamState>,
    max_cache_size: Option<usize>,
    address: String,
    remote_state: ParamState,
) {
    // A row above the revision ceiling (a corrupt or hostile write) is
    // ignored rather than adopted, as on the bus path.
    if remote_state.revision > clasp_core::state::MAX_REVISION {
        return;
    }
    // Make room before taking the entry: eviction scans the map and must not
    // run under a held shard lock.
    if !cache.contains_key(&address) {
        if let Some(max) = max_cache_size {
            if cache.len() >= max {
                evict_lru_from(cache);
            }
        }
    }
    match cache.entry(address) {
        Entry::Occupied(mut occupied) => {
            let rev = remote_state.revision;
            if occupied.get_mut().apply_remote(
                remote_state.value,
                rev,
                remote_state.origin.as_deref(),
                &remote_state.writer,
                remote_state.ttl,
            ) {
                trace!(revision = rev, "Synced remote param");
            }
        }
        Entry::Vacant(vacant) => {
            trace!(revision = remote_state.revision, "Synced new remote param");
            vacant.insert(remote_state);
        }
    }
}

/// Remove the least-recently-accessed cache entry to honor the cache cap.
fn evict_lru_from(cache: &DashMap<String, ParamState>) {
    let oldest = cache
        .iter()
        .min_by_key(|entry| entry.value().last_accessed)
        .map(|entry| entry.key().clone());
    if let Some(key) = oldest {
        cache.remove(&key);
    }
}

/// Get current timestamp in microseconds.
fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Decide whether a queued write may replace the durable row for its address.
///
/// `stored` is the `(revision, origin)` of the row DefraDB holds, or `None`
/// when there is no row. A write stamped with an origin (minted in cluster
/// revision mode) replaces the row only when its `(revision, origin)` is not
/// lower than the stored pair, so a pod holding an older value does not
/// overwrite a newer one written by another pod. An equal pair is the same
/// write and is allowed through (it refreshes access times and lock state).
///
/// A write with no origin comes from a node on the plain per-param counter,
/// which has no cross-node meaning (a node restarted without preload counts
/// from 1 again). It keeps the unconditional overwrite it always had.
fn durable_write_wins(
    stored: Option<(u64, Option<&str>)>,
    new_revision: u64,
    new_origin: Option<&str>,
) -> bool {
    match (stored, new_origin) {
        (None, _) | (Some(_), None) => true,
        (Some(stored), Some(_)) => (new_revision, new_origin) >= stored,
    }
}

/// Upsert a param document in DefraDB.
///
/// Queries for an existing doc by address, then creates or updates. An update
/// is skipped when [`durable_write_wins`] says the stored row is newer. The
/// read and the update are two requests, not one atomic compare-and-set, so
/// two nodes flushing the same address within one round trip can still leave
/// the lower write stored until the higher node flushes that address again.
async fn upsert_param(
    client: &DefraClient,
    address: &str,
    doc: &serde_json::Value,
) -> std::result::Result<(), DefraStateError> {
    // Check for existing doc, reading the revision and origin it holds
    let find_query = format!(
        r#"{{ ClaspParam(filter: {{ address: {{ _eq: {addr} }} }}) {{ _docID revision origin }} }}"#,
        addr = json!(address),
    );

    let data = client
        .graphql(&find_query, None)
        .await
        .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;

    let existing_doc = data
        .get("ClaspParam")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first());

    if let Some((existing_doc, existing)) =
        existing_doc.and_then(|d| d.get("_docID").and_then(|id| id.as_str()).map(|id| (d, id)))
    {
        let stored_revision = existing_doc["revision"].as_i64().unwrap_or(0).max(0) as u64;
        let stored_origin = existing_doc["origin"].as_str().filter(|s| !s.is_empty());
        let new_revision = doc["revision"].as_i64().unwrap_or(0).max(0) as u64;
        let new_origin = doc["origin"].as_str().filter(|s| !s.is_empty());
        if !durable_write_wins(
            Some((stored_revision, stored_origin)),
            new_revision,
            new_origin,
        ) {
            trace!(
                address = %address,
                stored_revision,
                new_revision,
                "Skipped write-back: DefraDB holds a newer write"
            );
            return Ok(());
        }

        // Update existing
        let update_query = format!(
            r#"mutation {{
                update_ClaspParam(docID: "{doc_id}", input: {{
                    value: {value}
                    valueType: {value_type}
                    revision: {revision}
                    writer: {writer}
                    timestamp: {timestamp}
                    lastAccessed: {last_accessed}
                    strategy: {strategy}
                    lockHolder: {lock_holder}
                    origin: {origin}
                    ttlMode: {ttl_mode}
                    ttlSecs: {ttl_secs}
                }}) {{
                    _docID
                }}
            }}"#,
            doc_id = existing,
            value = json!(doc["value"]),
            value_type = json!(doc["valueType"]),
            revision = doc["revision"],
            writer = json!(doc["writer"]),
            timestamp = doc["timestamp"],
            last_accessed = doc["lastAccessed"],
            strategy = json!(doc["strategy"]),
            lock_holder = json!(doc["lockHolder"]),
            origin = json!(doc["origin"]),
            ttl_mode = json!(doc["ttlMode"]),
            ttl_secs = doc["ttlSecs"],
        );

        client
            .graphql(&update_query, None)
            .await
            .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;
    } else {
        // Create new
        let create_query = format!(
            r#"mutation {{
                add_ClaspParam(input: {{
                    address: {address}
                    value: {value}
                    valueType: {value_type}
                    revision: {revision}
                    writer: {writer}
                    timestamp: {timestamp}
                    lastAccessed: {last_accessed}
                    strategy: {strategy}
                    lockHolder: {lock_holder}
                    origin: {origin}
                    ttlMode: {ttl_mode}
                    ttlSecs: {ttl_secs}
                }}) {{
                    _docID
                }}
            }}"#,
            address = json!(doc["address"]),
            value = json!(doc["value"]),
            value_type = json!(doc["valueType"]),
            revision = doc["revision"],
            writer = json!(doc["writer"]),
            timestamp = doc["timestamp"],
            last_accessed = doc["lastAccessed"],
            strategy = json!(doc["strategy"]),
            lock_holder = json!(doc["lockHolder"]),
            origin = json!(doc["origin"]),
            ttl_mode = json!(doc["ttlMode"]),
            ttl_secs = doc["ttlSecs"],
        );

        client
            .graphql(&create_query, None)
            .await
            .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;
    }

    Ok(())
}

/// Delete a param document from DefraDB by address.
async fn delete_param(
    client: &DefraClient,
    address: &str,
) -> std::result::Result<(), DefraStateError> {
    let find_query = format!(
        r#"{{ ClaspParam(filter: {{ address: {{ _eq: {addr} }} }}) {{ _docID }} }}"#,
        addr = json!(address),
    );

    let data = client
        .graphql(&find_query, None)
        .await
        .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;

    if let Some(existing) = data
        .get("ClaspParam")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|d| d.get("_docID"))
        .and_then(|id| id.as_str())
    {
        let delete_query = format!(
            r#"mutation {{ delete_ClaspParam(docID: "{doc_id}") {{ _docID }} }}"#,
            doc_id = existing,
        );

        client
            .graphql(&delete_query, None)
            .await
            .map_err(|e| DefraStateError::GraphQL(e.to_string()))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::{ConflictStrategy, Ttl, Value};

    /// Helper: create a store with no DefraDB connection (cache-only for unit tests).
    fn test_store() -> DefraStateStore {
        test_store_with_config(DefraStateConfig::default())
    }

    fn test_store_with_config(config: DefraStateConfig) -> DefraStateStore {
        DefraStateStore {
            cache: Arc::new(DashMap::new()),
            client: DefraClient::new("http://localhost:0"),
            write_queue: Arc::new(CoalescingWriteQueue::new(config.max_pending_writes)),
            writer_started: AtomicBool::new(false),
            sync_started: AtomicBool::new(false),
            config,
            cluster: RwLock::new(None),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
        }
    }

    #[test]
    fn pending_writes_coalesce_per_address() {
        // No writer started, so nothing drains. Repeated SETs to one address
        // must collapse to a single pending write rather than growing the
        // backlog with the write rate (the old unbounded-channel failure mode).
        let store = test_store();
        for i in 0..5_000 {
            store
                .set("/hot", Value::Int(i), "s1", None, false, false, None)
                .unwrap();
        }
        let stats = store.cache_stats();
        assert_eq!(stats.pending_writes, 1);
        assert_eq!(stats.write_coalesced, 4_999);
        assert_eq!(stats.write_evicted, 0);
        // The cache still holds the latest value.
        assert_eq!(store.get("/hot"), Some(Value::Int(4_999)));
    }

    #[test]
    fn pending_writes_stay_bounded_under_distinct_address_flood() {
        let config = DefraStateConfig {
            max_pending_writes: 64,
            ..Default::default()
        };
        let store = test_store_with_config(config);
        for i in 0..1_000 {
            store
                .set(
                    &format!("/p/{i}"),
                    Value::Int(i),
                    "s1",
                    None,
                    false,
                    false,
                    None,
                )
                .unwrap();
        }
        let stats = store.cache_stats();
        assert_eq!(stats.pending_writes, 64);
        assert_eq!(stats.write_evicted, 1_000 - 64);
    }

    #[test]
    fn write_through_cache() {
        let store = test_store();
        let rev = store
            .set("/test/a", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(rev, 1);

        // Cache should be updated immediately
        assert_eq!(store.get("/test/a"), Some(Value::Float(1.0)));
    }

    #[test]
    fn get_returns_cached() {
        let store = test_store();
        store
            .set("/test/b", Value::Int(42), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(store.get("/test/b"), Some(Value::Int(42)));
    }

    #[test]
    fn set_increments_revision() {
        let store = test_store();
        let r1 = store
            .set("/test/c", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(r1, 1);

        let r2 = store
            .set("/test/c", Value::Float(2.0), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(r2, 2);

        let r3 = store
            .set("/test/c", Value::Float(3.0), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(r3, 3);
    }

    #[test]
    fn conflict_lww() {
        let store = test_store();
        store
            .set("/test/d", Value::Float(1.0), "s1", None, false, false, None)
            .unwrap();

        // LWW: newer write wins (default strategy)
        let rev = store
            .set("/test/d", Value::Float(2.0), "s2", None, false, false, None)
            .unwrap();
        assert_eq!(rev, 2);
        assert_eq!(store.get("/test/d"), Some(Value::Float(2.0)));
    }

    #[test]
    fn conflict_max() {
        let store = test_store();
        store
            .set("/test/e", Value::Float(5.0), "s1", None, false, false, None)
            .unwrap();

        // Set strategy to Max
        if let Some(mut entry) = store.cache.get_mut("/test/e") {
            entry.strategy = ConflictStrategy::Max;
        }

        // Higher value wins
        let rev = store
            .set(
                "/test/e",
                Value::Float(10.0),
                "s2",
                None,
                false,
                false,
                None,
            )
            .unwrap();
        assert_eq!(rev, 2);
        assert_eq!(store.get("/test/e"), Some(Value::Float(10.0)));

        // Lower value rejected
        let result = store.set("/test/e", Value::Float(3.0), "s3", None, false, false, None);
        assert!(matches!(result, Err(UpdateError::ConflictRejected)));
        assert_eq!(store.get("/test/e"), Some(Value::Float(10.0)));
    }

    #[test]
    fn conflict_lock() {
        let store = test_store();

        // Session 1 takes lock
        store
            .set("/test/f", Value::Float(1.0), "s1", None, true, false, None)
            .unwrap();

        // Session 2 cannot write
        let result = store.set("/test/f", Value::Float(2.0), "s2", None, false, false, None);
        assert!(matches!(result, Err(UpdateError::LockHeld { .. })));

        // Session 1 can still write
        store
            .set("/test/f", Value::Float(3.0), "s1", None, false, false, None)
            .unwrap();
        assert_eq!(store.get("/test/f"), Some(Value::Float(3.0)));
    }

    #[test]
    fn cache_stats() {
        let store = test_store();
        store
            .set("/test/g", Value::Int(1), "s1", None, false, false, None)
            .unwrap();

        // Hit
        store.get("/test/g");
        // Miss
        store.get("/test/nonexistent");

        let stats = store.cache_stats();
        assert_eq!(stats.cached_params, 1);
        assert_eq!(stats.cache_hits, 1);
        assert_eq!(stats.cache_misses, 1);
    }

    #[test]
    fn cleanup_stale_removes_expired() {
        let store = test_store();

        // Insert a param with a very short absolute TTL
        store
            .set(
                "/test/h",
                Value::Float(1.0),
                "s1",
                None,
                false,
                false,
                Some(Ttl::Absolute(0)), // Expires immediately
            )
            .unwrap();

        // Insert a param with Never TTL
        store
            .set(
                "/test/i",
                Value::Float(2.0),
                "s1",
                None,
                false,
                false,
                Some(Ttl::Never),
            )
            .unwrap();

        // Small sleep to ensure absolute TTL (0 seconds) has expired
        std::thread::sleep(std::time::Duration::from_millis(5));

        let removed = store.cleanup_stale(Duration::from_secs(3600));
        assert_eq!(removed, 1);
        assert!(store.get("/test/h").is_none());
        assert!(store.get("/test/i").is_some());
    }

    #[test]
    fn get_matching_returns_matches() {
        let store = test_store();
        store
            .set(
                "/synth/osc1/freq",
                Value::Float(440.0),
                "s1",
                None,
                false,
                false,
                None,
            )
            .unwrap();
        store
            .set(
                "/synth/osc1/amp",
                Value::Float(0.8),
                "s1",
                None,
                false,
                false,
                None,
            )
            .unwrap();
        store
            .set(
                "/mixer/ch1/vol",
                Value::Float(0.5),
                "s1",
                None,
                false,
                false,
                None,
            )
            .unwrap();

        let matches = store.get_matching("/synth/**");
        assert_eq!(matches.len(), 2);
    }

    #[test]
    fn remove_deletes_from_cache() {
        let store = test_store();
        store
            .set("/test/j", Value::Int(99), "s1", None, false, false, None)
            .unwrap();
        assert!(store.get("/test/j").is_some());

        let removed = store.remove("/test/j");
        assert!(removed.is_some());
        assert!(store.get("/test/j").is_none());
    }

    #[test]
    fn clear_cache_empties_store() {
        let store = test_store();
        store
            .set("/test/k", Value::Int(1), "s1", None, false, false, None)
            .unwrap();
        store
            .set("/test/l", Value::Int(2), "s1", None, false, false, None)
            .unwrap();

        assert_eq!(store.len(), 2);
        store.clear_cache();
        assert!(store.is_empty());
    }

    #[test]
    fn cache_is_shared_so_a_handle_clone_writes_through() {
        // The sync task captures `Arc::clone(&self.cache)`; a write through that
        // handle must be visible to the store's reads. With the old by-value
        // DashMap this clone was a disconnected copy and the store saw nothing,
        // which is exactly the poll-sync inertness this share fixes.
        let store = test_store();
        let shared = Arc::clone(&store.cache);
        shared.insert(
            "/synced/x".to_string(),
            ParamState::new(Value::Int(7), "remote".to_string()),
        );
        assert_eq!(
            store.get("/synced/x"),
            Some(Value::Int(7)),
            "the store must read writes made through a shared cache handle"
        );
    }

    #[test]
    fn apply_remote_is_revision_aware_on_the_cache() {
        let store = test_store();
        // Absent address: created at the remote revision.
        assert!(store.apply_remote("/r/x", Value::Int(1), 3, None, "remote", None));
        assert_eq!(store.get_state("/r/x").unwrap().revision, 3);

        // Strictly newer: adopted.
        assert!(store.apply_remote("/r/x", Value::Int(2), 4, None, "remote", None));
        assert_eq!(store.get("/r/x"), Some(Value::Int(2)));

        // Stale or equal: ignored.
        assert!(!store.apply_remote("/r/x", Value::Int(9), 4, None, "remote", None));
        assert!(!store.apply_remote("/r/x", Value::Int(9), 2, None, "remote", None));
        assert_eq!(store.get("/r/x"), Some(Value::Int(2)));
    }

    /// A store in cluster revision mode whose clock the test steps by hand.
    fn cluster_store(origin: &str, start: u64) -> (Arc<AtomicU64>, DefraStateStore) {
        let now = Arc::new(AtomicU64::new(start));
        let handle = Arc::clone(&now);
        let store = test_store();
        store.set_cluster_revisions(ClusterRevisions::with_clock(
            origin,
            Arc::new(move || handle.load(Ordering::SeqCst)),
        ));
        (now, store)
    }

    fn set_int(store: &DefraStateStore, address: &str, value: i64) -> u64 {
        store
            .set(address, Value::Int(value), "s1", None, false, false, None)
            .unwrap()
    }

    fn remote_row(value: i64, revision: u64, origin: Option<&str>) -> ParamState {
        let mut state = ParamState::new(Value::Int(value), "remote".to_string());
        state.revision = revision;
        state.origin = origin.map(str::to_string);
        state
    }

    #[test]
    fn cluster_mode_mints_from_the_clock_and_stamps_the_origin() {
        let (now, store) = cluster_store("pod-a", 1_000_000);
        // Cache miss: the first revision is the clock, not 1.
        assert_eq!(set_int(&store, "/c/x", 1), 1_000_000);
        // Clock stands still: strictly forward.
        assert_eq!(set_int(&store, "/c/x", 2), 1_000_001);
        now.store(2_000_000, Ordering::SeqCst);
        assert_eq!(set_int(&store, "/c/x", 3), 2_000_000);
        let state = store.get_state("/c/x").unwrap();
        assert_eq!(state.origin.as_deref(), Some("pod-a"));
    }

    #[test]
    fn cluster_mode_mints_past_a_higher_remote_revision() {
        let (_now, store) = cluster_store("pod-a", 1_000);
        assert!(store.apply_remote("/c/x", Value::Int(1), 9_000, Some("pod-b"), "remote", None));
        assert_eq!(set_int(&store, "/c/x", 2), 9_001);
    }

    #[test]
    fn apply_remote_breaks_an_equal_revision_tie_by_origin() {
        let (_now, a) = cluster_store("pod-a", 500);
        let (_now, b) = cluster_store("pod-b", 500);
        assert_eq!(set_int(&a, "/t/x", 1), 500);
        assert_eq!(set_int(&b, "/t/x", 2), 500);

        assert!(a.apply_remote("/t/x", Value::Int(2), 500, Some("pod-b"), "remote", None));
        assert!(!b.apply_remote("/t/x", Value::Int(1), 500, Some("pod-a"), "remote", None));
        // Redelivery is a duplicate.
        assert!(!a.apply_remote("/t/x", Value::Int(2), 500, Some("pod-b"), "remote", None));

        assert_eq!(a.get("/t/x"), Some(Value::Int(2)));
        assert_eq!(b.get("/t/x"), Some(Value::Int(2)));
        assert_eq!(
            a.get_state("/t/x").unwrap().origin.as_deref(),
            Some("pod-b")
        );
    }

    #[test]
    fn apply_remote_does_not_queue_a_write_back() {
        let store = test_store();
        assert!(store.apply_remote("/r/q", Value::Int(1), 3, Some("pod-b"), "remote", None));
        assert_eq!(store.cache_stats().pending_writes, 0);
    }

    #[test]
    fn revisions_above_the_ceiling_are_rejected_on_both_cross_node_paths() {
        let (_now, store) = cluster_store("pod-a", 500);
        let huge = clasp_core::state::MAX_REVISION + 1;
        // Bus path: an existing param and an absent one.
        set_int(&store, "/t/x", 1);
        for (address, revision) in [("/t/x", huge), ("/t/y", huge), ("/t/y", u64::MAX)] {
            assert!(!store.apply_remote(
                address,
                Value::Int(9),
                revision,
                Some("pod-z"),
                "r",
                None
            ));
        }
        assert_eq!(store.get("/t/x"), Some(Value::Int(1)));
        assert_eq!(store.get("/t/y"), None);

        // Poll-sync path: an existing param and an absent one.
        for address in ["/t/x", "/t/z"] {
            merge_synced_param(
                &store.cache,
                None,
                address.to_string(),
                remote_row(9, u64::MAX, Some("pod-z")),
            );
        }
        assert_eq!(store.get("/t/x"), Some(Value::Int(1)));
        assert_eq!(store.get("/t/z"), None);
    }

    #[test]
    fn poll_sync_merge_uses_the_same_tiebreak() {
        let (_now, store) = cluster_store("pod-a", 500);
        assert_eq!(set_int(&store, "/t/x", 1), 500);

        // A durable row at the same revision from a lower origin loses.
        merge_synced_param(
            &store.cache,
            None,
            "/t/x".to_string(),
            remote_row(7, 500, Some("pod-0")),
        );
        assert_eq!(store.get("/t/x"), Some(Value::Int(1)));

        // The same revision from a higher origin wins.
        merge_synced_param(
            &store.cache,
            None,
            "/t/x".to_string(),
            remote_row(8, 500, Some("pod-b")),
        );
        assert_eq!(store.get("/t/x"), Some(Value::Int(8)));
        assert_eq!(
            store.get_state("/t/x").unwrap().origin.as_deref(),
            Some("pod-b")
        );

        // A lower revision loses whatever its origin.
        merge_synced_param(
            &store.cache,
            None,
            "/t/x".to_string(),
            remote_row(9, 499, Some("pod-z")),
        );
        assert_eq!(store.get("/t/x"), Some(Value::Int(8)));
    }

    #[test]
    fn poll_sync_merge_creates_an_absent_param_with_its_origin() {
        let store = test_store();
        merge_synced_param(
            &store.cache,
            None,
            "/new/x".to_string(),
            remote_row(4, 77, Some("pod-b")),
        );
        let state = store.get_state("/new/x").unwrap();
        assert_eq!(state.revision, 77);
        assert_eq!(state.origin.as_deref(), Some("pod-b"));
    }

    #[test]
    fn poll_sync_merge_honors_the_cache_cap_for_a_new_param() {
        let config = DefraStateConfig {
            max_cache_size: Some(2),
            ..Default::default()
        };
        let store = test_store_with_config(config);
        set_int(&store, "/cap/a", 1);
        set_int(&store, "/cap/b", 2);
        merge_synced_param(
            &store.cache,
            Some(2),
            "/cap/c".to_string(),
            remote_row(3, 5, None),
        );
        assert_eq!(store.len(), 2, "one param evicted to make room");
        assert_eq!(store.get("/cap/c"), Some(Value::Int(3)));
    }

    #[test]
    fn concurrent_first_set_and_remote_apply_keep_the_higher_write() {
        // A local first SET and a remote apply of the same absent address race
        // from two threads. Whichever order they land in, the cache must end on
        // the higher (revision, origin). Before the entry API was used, the
        // later blind insert could replace the earlier write whatever its rank.
        for round in 0..200 {
            let (_now, store) = cluster_store("pod-a", 500);
            let store = Arc::new(store);
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let address = format!("/race/{round}");

            let local = {
                let (store, barrier, address) =
                    (Arc::clone(&store), Arc::clone(&barrier), address.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    set_int(&store, &address, 1)
                })
            };
            let remote = {
                let (store, barrier, address) =
                    (Arc::clone(&store), Arc::clone(&barrier), address.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    // Far above the local clock, so it must win in any order.
                    store.apply_remote(
                        &address,
                        Value::Int(2),
                        1_000_000,
                        Some("pod-b"),
                        "remote",
                        None,
                    )
                })
            };
            let local_rev = local.join().unwrap();
            let remote_applied = remote.join().unwrap();

            let state = store.get_state(&address).unwrap();
            if remote_applied {
                // Remote landed first or second; a later local write mints
                // above it, an earlier one is replaced by it.
                assert!(
                    (state.revision == 1_000_000 && state.value == Value::Int(2))
                        || (state.revision == 1_000_001 && local_rev == 1_000_001),
                    "round {round}: unexpected state {state:?} (local rev {local_rev})"
                );
            } else {
                // The local write saw the remote one and minted past it.
                panic!("round {round}: a remote write above the local clock was dropped");
            }
        }
    }

    #[test]
    fn durable_write_decision() {
        // No row yet: always write.
        assert!(durable_write_wins(None, 1, None));
        assert!(durable_write_wins(None, 500, Some("pod-a")));

        // Higher revision replaces the row; lower does not.
        assert!(durable_write_wins(
            Some((500, Some("pod-b"))),
            501,
            Some("pod-a")
        ));
        assert!(!durable_write_wins(
            Some((500, Some("pod-a"))),
            499,
            Some("pod-z")
        ));

        // Equal revision: the higher origin replaces the row, the lower does
        // not, and the same write again is allowed through.
        assert!(durable_write_wins(
            Some((500, Some("pod-a"))),
            500,
            Some("pod-b")
        ));
        assert!(!durable_write_wins(
            Some((500, Some("pod-b"))),
            500,
            Some("pod-a")
        ));
        assert!(durable_write_wins(
            Some((500, Some("pod-a"))),
            500,
            Some("pod-a")
        ));

        // A stamped write over a row with no origin: revision decides, and at
        // an equal revision the stamped write is higher.
        assert!(durable_write_wins(Some((500, None)), 500, Some("pod-a")));
        assert!(!durable_write_wins(Some((501, None)), 500, Some("pod-a")));

        // A write with no origin (single node, plain counter) is never held
        // back, even by a higher stored revision: a node restarted without
        // preload counts from 1 again and must still persist.
        assert!(durable_write_wins(Some((50, None)), 1, None));
        assert!(durable_write_wins(Some((50, Some("pod-a"))), 1, None));
    }

    #[tokio::test]
    async fn start_sync_stops_when_shutdown_sender_drops() {
        // The poll-sync task must terminate when its only shutdown sender is
        // dropped (the lifecycle the DefraDB backend relies on to stop the task
        // when it is dropped). This guards the changed()-errors break arm
        // without needing a DefraDB. The store URL is unroutable, so any tick
        // that races ahead fails fast rather than blocking.
        let store = test_store();
        let (tx, rx) = tokio::sync::watch::channel(false);
        let handle = store.start_sync(rx);
        drop(tx);
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("sync task should stop promptly after its shutdown sender drops")
            .expect("sync task panicked");
    }

    #[tokio::test]
    async fn start_sync_is_idempotent() {
        // A second start_sync must not spawn a second poll loop; it returns an
        // already-finished task.
        let store = test_store();
        let (_tx, rx1) = tokio::sync::watch::channel(false);
        let _first = store.start_sync(rx1);
        let (_tx2, rx2) = tokio::sync::watch::channel(false);
        let second = store.start_sync(rx2);
        tokio::time::timeout(Duration::from_secs(1), second)
            .await
            .expect("the second start_sync should return an immediately-complete task")
            .expect("task panicked");
    }

    // -- Integration tests (require a running DefraDB instance) ----------------

    #[tokio::test]
    #[ignore]
    async fn test_write_through_persists() {
        let store = DefraStateStore::new("http://localhost:9181", DefraStateConfig::default())
            .await
            .unwrap();
        let _writer = store.start_writer();

        store
            .set(
                "/integration/persist",
                Value::Float(42.0),
                "test-session",
                None,
                false,
                false,
                None,
            )
            .unwrap();

        // Give the writer time to flush
        tokio::time::sleep(Duration::from_millis(500)).await;

        // Verify by fetching from DefraDB directly
        let val = store.get_or_fetch("/integration/persist").await.unwrap();
        assert_eq!(val, Some(Value::Float(42.0)));
    }

    #[tokio::test]
    #[ignore]
    async fn test_load_from_defra() {
        // Insert directly into DefraDB, then load
        let client = DefraClient::new("http://localhost:9181");
        client.add_schema(CLASP_PARAM_SCHEMA).await.unwrap();
        let unique_addr = format!(
            "/integration/load-test/{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let doc = serde_json::json!({
            "address": &unique_addr,
            "value": "123",
            "valueType": "int",
            "revision": 1,
            "writer": "direct",
            "timestamp": 1700000000_i64,
            "lastAccessed": 1700000000_i64,
            "strategy": "lww",
            "lockHolder": "",
            "origin": "",
            "ttlMode": "none",
            "ttlSecs": 0,
        });

        let create_query = format!(
            r#"mutation {{ add_ClaspParam(input: {{
                address: "{unique_addr}"
                value: "123"
                valueType: "int"
                revision: 1
                writer: "direct"
                timestamp: 1700000000
                lastAccessed: 1700000000
                strategy: "lww"
                lockHolder: ""
                origin: ""
                ttlMode: "none"
                ttlSecs: 0
            }}) {{ _docID }} }}"#
        );
        let _ = doc; // used for documentation
        client.graphql(&create_query, None).await.unwrap();

        // Create store with preload
        let config = DefraStateConfig {
            preload: true,
            ..Default::default()
        };
        let store = DefraStateStore::new("http://localhost:9181", config)
            .await
            .unwrap();

        let val = store.get(&unique_addr);
        assert_eq!(val, Some(Value::Int(123)));
    }

    #[tokio::test]
    #[ignore]
    async fn test_two_store_sync() {
        // This test requires two DefraDB nodes in a P2P network.
        // Store A writes to node 1, DefraDB syncs to node 2 via Merkle CRDTs,
        // then Store B (on node 2) loads and sees the data.

        let store_a = DefraStateStore::new("http://localhost:9181", DefraStateConfig::default())
            .await
            .unwrap();
        let _writer_a = store_a.start_writer();

        let unique_addr = format!(
            "/integration/p2p-sync/{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        store_a
            .set(
                &unique_addr,
                Value::String("hello from A".into()),
                "store-a",
                None,
                false,
                false,
                None,
            )
            .unwrap();

        // Flush write-through, then wait for P2P propagation
        let _ = store_a.flush().await;
        tokio::time::sleep(Duration::from_secs(5)).await;

        // Store B connects to node 2 with preload
        let store_b = match DefraStateStore::new(
            "http://localhost:9182",
            DefraStateConfig {
                preload: true,
                ..Default::default()
            },
        )
        .await
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Store B creation failed (DefraDB node 2 may be unavailable): {e}");
                return; // Skip test if node 2 is not ready
            }
        };

        let val = store_b.get(&unique_addr);
        assert_eq!(val, Some(Value::String("hello from A".into())));
    }
}
