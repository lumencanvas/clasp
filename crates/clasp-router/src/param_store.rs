//! A cluster's params in NATS JetStream key-value buckets (feature `nats`;
//! see [`clasp_bus::param_kv`] and [`Router::with_param_kv`]).
//!
//! The buckets take the place of the other pods' memory as the place a pod
//! gets values from:
//!
//! - Write-back: a param this pod's clients set goes to the bus as before,
//!   and is queued here. Every [`FLUSH_INTERVAL`] the queue, one value per
//!   address, is written to the buckets, keeping the newer of the stored and
//!   the written value. If the stored one is newer, this pod takes it.
//! - Fetch: when this pod starts to need a bus subject (a first subscriber,
//!   or a resync after the bus reconnects), it reads the values under the
//!   subject from the buckets instead of asking the other pods, and reads
//!   them again [`RESCAN_DELAY`] later: a value another pod set just before
//!   this pod subscribed reached neither the subscription nor, until that
//!   pod's next flush, the buckets. A subject asked for while its fetch
//!   runs gets one more round, and at most [`MAX_CONCURRENT_SCANS`] scans
//!   run at once, so clients subscribing in a loop cannot flood NATS.
//! - Read-through: a GET reads the address from the buckets first, so a pod
//!   with no interest in an address still answers its newest value. So does
//!   a conditional SET on a param no subject this pod holds covers (see
//!   [`crate::write_path::read_for_condition`]).
//! - Interest-scoped cache: a pod keeps in memory only the params under the
//!   bus subjects it holds, and those set or read in lately; it drops the
//!   rest, which the buckets hold (see [`sweep`]).
//! - Strict params: a write to an address under a strict pattern is decided
//!   by a compare-and-set on its bucket entry before it is applied anywhere,
//!   so revision checks and locks hold across the cluster (see [`strict`]).
//!
//! A value read from the buckets goes through
//! [`Deliverer::deliver_remote_set`], like a SET from another pod: it
//! applies only if newer than what this pod holds, and only then reaches
//! local subscribers.
//!
//! TTL: a value goes to the buckets with its param's TTL as a per-key TTL,
//! counted from that write: the SET's own, else one an earlier SET gave the
//! param, else the router's param TTL (see [`bucket_ttl`]). A sliding TTL is
//! not refreshed by reads, here or on other pods.
//!
//! What it does not do: a bucket write is not on the SET's path, so a value
//! set less than a flush interval before its pod dies may be lost from the
//! buckets (the pods that got it over the bus still hold it, until their
//! sweep drops it).
//!
//! [`Router::with_param_kv`]: crate::Router::with_param_kv

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use clasp_bus::param_kv::kv_filter;
use clasp_bus::{KvValue, ParamKv, PutOutcome};
use clasp_core::{codec, Message, Ttl};
use futures::StreamExt;
use tracing::{debug, warn};

use crate::delivery::Deliverer;
use crate::state::RouterState;

mod fetches;
mod leases;
mod scan_warnings;
pub(crate) mod strict;
mod sweep;
mod write_warnings;

pub(crate) use sweep::DEFAULT_CACHE_KEEP;

/// How often queued values are written to the buckets.
pub(crate) const FLUSH_INTERVAL: Duration = Duration::from_millis(50);

/// How long after its first scan a fetch scans again. Ten flush intervals:
/// by then a value another pod set before this pod subscribed is in the
/// buckets, unless that pod's write-back is badly behind.
const RESCAN_DELAY: Duration = Duration::from_millis(500);

/// Bucket scans one pod runs at once, across all subjects.
const MAX_CONCURRENT_SCANS: usize = 4;

/// Bucket writes in flight at once.
const MAX_CONCURRENT_WRITES: usize = 32;

/// Longest a GET waits for the buckets before answering from this pod.
const READ_TIMEOUT: Duration = Duration::from_secs(1);

/// The param buckets, as one router uses them.
pub(crate) struct ParamStore {
    kv: Arc<ParamKv>,
    pod_id: String,
    root: String,
    deliverer: Deliverer,
    /// This pod's params, for the TTL an earlier SET gave one.
    state: Arc<RouterState>,
    /// The TTL of a param that has none of its own.
    default_ttl: Option<Duration>,
    pending: parking_lot::Mutex<HashMap<String, Pending>>,
    fetches: parking_lot::Mutex<fetches::Fetches>,
    scans: tokio::sync::Semaphore,
    /// Scans that missed a bucket, logged a line per window.
    scan_warnings: parking_lot::Mutex<scan_warnings::ScanWarnings>,
    /// Failed write-backs, logged a line per window.
    write_warnings: parking_lot::Mutex<write_warnings::WriteWarnings>,
    /// The subjects this pod holds, for the sweep. Weak: the bus interest
    /// holds this store.
    interest: std::sync::Weak<crate::bus_interest::BusInterest>,
    /// How long an unneeded param stays in memory; `None` keeps all.
    keep: Option<Duration>,
    /// Addresses whose writes are decided in the buckets.
    strict: Vec<clasp_core::address::Pattern>,
    /// Mints the revisions of strict writes.
    revisions: clasp_core::state::ClusterRevisions,
    /// How long a strict lock lasts unless it is renewed.
    lease: Duration,
    /// The strict locks this pod's sessions hold.
    leases: leases::Leases,
}

/// How a router uses the param buckets, as its builder sets it.
#[derive(Clone)]
pub(crate) struct KvOptions {
    pub kv: Option<Arc<ParamKv>>,
    pub keep: Option<Duration>,
    pub strict: Vec<clasp_core::address::Pattern>,
    pub lease: Duration,
}

impl Default for KvOptions {
    fn default() -> Self {
        Self {
            kv: None,
            keep: Some(DEFAULT_CACHE_KEEP),
            strict: Vec::new(),
            lease: strict::DEFAULT_LOCK_LEASE,
        }
    }
}

struct Pending {
    value: KvValue,
    ttl: Option<Duration>,
}

/// Where a [`ParamStore`] reads and delivers values.
pub(crate) struct ParamStoreParts {
    pub kv: Arc<ParamKv>,
    pub pod_id: String,
    /// The bus subject root.
    pub root: String,
    pub deliverer: Deliverer,
    pub state: Arc<RouterState>,
    /// The TTL of a param that has none of its own.
    pub default_ttl: Option<Duration>,
    pub interest: std::sync::Weak<crate::bus_interest::BusInterest>,
    /// How long a param no subscriber here needs stays in memory after it
    /// was last written or read; `None` keeps every param.
    pub keep: Option<Duration>,
    /// Addresses whose writes are decided in the buckets.
    pub strict: Vec<clasp_core::address::Pattern>,
    /// How long a strict lock lasts unless it is renewed.
    pub lease: Duration,
}

/// The per-key TTL a value goes to the buckets with: the SET's own `ttl`,
/// else `held` (one an earlier SET gave the param), else `default`. A param
/// that never expires has none, and 0 seconds becomes the shortest TTL NATS
/// takes, one second.
pub(crate) fn bucket_ttl(
    ttl: Option<Ttl>,
    held: Option<Ttl>,
    default: Option<Duration>,
) -> Option<Duration> {
    match ttl.or(held) {
        Some(Ttl::Never) => None,
        Some(Ttl::Sliding(secs) | Ttl::Absolute(secs)) => {
            Some(Duration::from_secs(u64::from(secs).max(1)))
        }
        None => default,
    }
}

impl ParamStore {
    pub(crate) fn new(parts: ParamStoreParts) -> Self {
        let ParamStoreParts {
            kv,
            pod_id,
            root,
            deliverer,
            state,
            default_ttl,
            interest,
            keep,
            strict,
            lease,
        } = parts;
        Self {
            revisions: clasp_core::state::ClusterRevisions::new(pod_id.clone()),
            strict,
            lease,
            leases: Default::default(),
            kv,
            pod_id,
            root,
            deliverer,
            state,
            default_ttl,
            pending: Default::default(),
            fetches: Default::default(),
            scans: tokio::sync::Semaphore::new(MAX_CONCURRENT_SCANS),
            scan_warnings: Default::default(),
            write_warnings: Default::default(),
            interest,
            keep,
        }
    }

    /// Queue `frame` for the buckets if it is a SET this pod minted: one
    /// with a revision. Anything else is left alone, and so is a SET to a
    /// strict address: a strict write is in the buckets before it is
    /// published, and any other write there must not replace it and its
    /// lock.
    pub(crate) fn queue(&self, frame: &Bytes) {
        // Most bus traffic is not a SET; skip it without decoding.
        if codec::peek_message_type(frame).is_some_and(|t| t != codec::msg::SET) {
            return;
        }
        let Ok((Message::Set(set), _)) = codec::decode(frame) else {
            return;
        };
        let Some(revision) = set.revision else {
            return;
        };
        if self.is_strict(&set.address) {
            return;
        }
        let ttl = self.ttl_for(&set);
        let value = KvValue {
            revision,
            origin: self.pod_id.clone(),
            frame: frame.clone(),
            lock: None,
        };
        let mut pending = self.pending.lock();
        match pending.get(&set.address) {
            Some(queued) if !value.is_newer_than(&queued.value) => {}
            _ => {
                pending.insert(set.address, Pending { value, ttl });
            }
        }
    }

    /// The bucket TTL of a write of `set` (see [`bucket_ttl`]).
    fn ttl_for(&self, set: &clasp_core::SetMessage) -> Option<Duration> {
        let held = match set.ttl {
            Some(_) => None,
            None => self.state.get_state(&set.address).and_then(|p| p.ttl),
        };
        bucket_ttl(set.ttl, held, self.default_ttl)
    }

    /// Write everything queued. A value the buckets hold newer is taken; a
    /// write that fails is queued again unless a newer one took its place.
    pub(crate) async fn flush(&self) {
        let batch: Vec<(String, Pending)> = std::mem::take(&mut *self.pending.lock())
            .into_iter()
            .collect();
        if batch.is_empty() {
            return;
        }
        let failed = parking_lot::Mutex::new((0usize, None::<String>));
        futures::stream::iter(batch)
            .for_each_concurrent(MAX_CONCURRENT_WRITES, |(address, queued)| {
                let failed = &failed;
                async move {
                    match self
                        .kv
                        .put_if_newer(&address, &queued.value, queued.ttl)
                        .await
                    {
                        Ok(PutOutcome::Stored) => crate::telemetry::param_kv("write", "stored"),
                        Ok(PutOutcome::Newer(stored)) => {
                            crate::telemetry::param_kv("write", "newer");
                            self.apply(&stored);
                        }
                        Err(e) => {
                            crate::telemetry::param_kv("write", "error");
                            let mut failed = failed.lock();
                            failed.0 += 1;
                            failed.1.get_or_insert_with(|| format!("{address}: {e}"));
                            drop(failed);
                            self.pending.lock().entry(address).or_insert(queued);
                        }
                    }
                }
            })
            .await;
        // Not one line per param: when NATS is unreachable every queued
        // param fails at once, thousands a second. And not one per flush
        // either, 20 a second: the first, then one per window.
        if let (count @ 1.., Some(first)) = failed.into_inner() {
            let line = self
                .write_warnings
                .lock()
                .record(count, first, std::time::Instant::now());
            if let Some(line) = line {
                warn!("{}", line);
            }
        }
    }

    /// Apply the values the buckets hold under the bus `subject`, now and
    /// again after [`RESCAN_DELAY`]. If a fetch for the subject is running,
    /// it does one more round instead.
    pub(crate) fn fetch(self: &Arc<Self>, subject: String) {
        if !self.fetches.lock().request(&subject) {
            return;
        }
        let store = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                store.scan(&subject).await;
                tokio::time::sleep(RESCAN_DELAY).await;
                let complete = store.scan(&subject).await;
                if !store.fetches.lock().round_done(&subject, complete) {
                    break;
                }
            }
        });
    }

    /// Apply the values under `subject` from every bucket that answers.
    /// True if they all did.
    async fn scan(&self, subject: &str) -> bool {
        let Some(filter) = kv_filter(&self.root, subject) else {
            return true;
        };
        let Ok(_permit) = self.scans.acquire().await else {
            return true;
        };
        let scan = self.kv.scan(&filter).await;
        for value in &scan.values {
            self.apply(value);
        }
        if let Some(e) = scan.errors.first() {
            crate::telemetry::param_kv("scan", "error");
            // After a reconnect every held subject is fetched again: one
            // line for the first failure, then one per window.
            let line = self.scan_warnings.lock().record(
                subject,
                scan.errors.len(),
                &e.to_string(),
                std::time::Instant::now(),
            );
            if let Some(line) = line {
                warn!("{}", line);
            }
            return false;
        }
        crate::telemetry::param_kv("scan", "ok");
        debug!("Fetched {} param(s) under {}", scan.values.len(), subject);
        true
    }

    /// Apply the value the buckets hold for `address`, waiting at most
    /// [`READ_TIMEOUT`]. On a timeout or error this pod's own value stands,
    /// and at once while the bus is down: the buckets are read on its
    /// connection (see [`crate::Router::with_param_kv`]), so the read could only
    /// time out.
    pub(crate) async fn read_through(&self, address: &str) {
        if self
            .interest
            .upgrade()
            .is_some_and(|interest| !interest.connected())
        {
            crate::telemetry::param_kv("read", "error");
            return;
        }
        match tokio::time::timeout(READ_TIMEOUT, self.kv.get(address)).await {
            Ok(Ok(Some(value))) => {
                crate::telemetry::param_kv("read", "hit");
                self.apply(&value);
            }
            Ok(Ok(None)) => crate::telemetry::param_kv("read", "miss"),
            Ok(Err(e)) => {
                crate::telemetry::param_kv("read", "error");
                debug!("Param read for {} failed: {}", address, e);
            }
            Err(_) => {
                crate::telemetry::param_kv("read", "error");
                debug!("Param read for {} timed out", address);
            }
        }
    }

    fn apply(&self, value: &KvValue) {
        match codec::decode(&value.frame) {
            Ok((message, _)) => {
                self.deliverer
                    .deliver_remote_set(&message, &value.frame, &value.origin)
            }
            Err(e) => debug!("Undecodable param value from the buckets: {}", e),
        }
    }

    /// Flush every [`FLUSH_INTERVAL`] until `shutdown` changes, then once
    /// more.
    pub(crate) fn spawn_writer<G: Send + 'static>(
        self: Arc<Self>,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
        alive: G,
    ) {
        tokio::spawn(async move {
            let _alive = alive;
            let mut tick = tokio::time::interval(FLUSH_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let sweep_every = self.keep.map(sweep::ticks_between);
            let mut ticks = 0;
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    _ = tick.tick() => {
                        self.flush().await;
                        let now = std::time::Instant::now();
                        let scans = self.scan_warnings.lock().due(now);
                        let writes = self.write_warnings.lock().due(now);
                        for line in scans.into_iter().chain(writes) {
                            warn!("{}", line);
                        }
                        ticks += 1;
                        if sweep_every.is_some_and(|every| ticks >= every) {
                            ticks = 0;
                            // A sweep looks at every param, tens of
                            // milliseconds for 100k: not on an async worker.
                            let store = Arc::clone(&self);
                            let _ = tokio::task::spawn_blocking(move || store.sweep()).await;
                        }
                    }
                }
            }
            self.flush().await;
        });
    }
}

#[cfg(test)]
mod tests;
