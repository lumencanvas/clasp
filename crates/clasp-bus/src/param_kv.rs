//! Params in NATS JetStream key-value buckets (feature `nats`): one shared,
//! durable copy of every param in a cluster.
//!
//! Without it, a param lives only in the memory of the pods that saw it
//! written, and a pod that needs one asks the others (see
//! [`crate::state_sync`]). With it, each pod writes the values its clients
//! set back to the buckets and reads from them what it does not hold: the
//! values under a subject it starts to need, a GET of an address it has no
//! interest in, the writes it missed while cut off from NATS. A value
//! survives every pod restarting, and a pod that dies takes nothing with it.
//!
//! A write keeps the newer of the stored value and the written one by
//! `(revision, origin)`, the order every pod already uses for a param
//! (see [`KvValue::is_newer_than`]). It is a compare-and-set on the key's
//! last sequence, so two pods writing one key at once cannot leave the
//! older value behind: the loser reads the winner and stops, or retries.
//!
//! See [`keys`] for where a param lives. A value with a TTL is stored with
//! a per-key TTL, and the server removes it when that runs out; the buckets
//! need NATS 2.11 or later for that.

use std::time::Duration;

use async_nats::jetstream::{
    self,
    consumer::{pull, pull::MessagesErrorKind, AckPolicy, DeliverPolicy},
    context::PublishErrorKind,
    kv::{self, Operation},
    stream::StorageType,
};
use async_nats::{HeaderMap, HeaderValue};
use bytes::Bytes;
use futures::StreamExt;

use crate::bus::{BusError, BusResult};

mod buckets;
pub mod keys;
pub use keys::{bucket_of, buckets_for, kv_filter, kv_key, KvLock, KvValue, KV_BUCKETS};

/// The default bucket name prefix: buckets `clasp-params-00` to `-15`.
pub const DEFAULT_KV_PREFIX: &str = "clasp-params";

/// Tries of one compare-and-set write before giving up to other writers.
const CAS_ATTEMPTS: usize = 5;

/// Longest a scan of one bucket may take.
const SCAN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a scan waits before pulling again when its pull found no
/// responder: the consumer was just made, and in a cluster the server it
/// lives on may not have told the client's server about it yet.
const NO_RESPONDERS_BACKOFF: Duration = Duration::from_millis(25);

/// How long the server keeps the marker it leaves when a value's TTL runs
/// out, so a watcher learns the value is gone.
const MARKER_TTL: Duration = Duration::from_secs(60);

/// The header the server sets on a delete or purge marker.
const KV_OPERATION_HEADER: &str = "KV-Operation";

/// How the buckets are set up.
#[derive(Debug, Clone)]
pub struct ParamKvConfig {
    /// Bucket name prefix; bucket `i` is `<prefix>-<i, two digits>`.
    pub prefix: String,
    /// Replicas of each bucket the pod makes (1 on a single NATS server; 3
    /// in production). A bucket that exists keeps its own.
    pub replicas: usize,
    /// Keep the buckets in memory instead of on disk.
    pub memory: bool,
}

impl Default for ParamKvConfig {
    fn default() -> Self {
        Self {
            prefix: DEFAULT_KV_PREFIX.to_string(),
            replicas: 1,
            memory: false,
        }
    }
}

/// What a [`ParamKv::scan`] read.
#[derive(Debug, Default)]
pub struct Scan {
    /// The matching values in every bucket that answered.
    pub values: Vec<KvValue>,
    /// One error for each bucket that did not.
    pub errors: Vec<BusError>,
}

impl Scan {
    /// Whether every bucket answered.
    pub fn is_complete(&self) -> bool {
        self.errors.is_empty()
    }
}

/// What a [`ParamKv::put_if_newer`] left in the bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutOutcome {
    /// The written value, or the same one written before.
    Stored,
    /// A newer value, which stays. The writer should take it.
    Newer(KvValue),
}

/// What a bucket holds for an address, for a compare-and-set
/// ([`ParamKv::put_at`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvEntry {
    /// The value, if there is one this version reads.
    pub value: Option<KvValue>,
    /// The entry's sequence in its bucket: 0 if there has never been one. A
    /// delete or TTL marker has a sequence and no value.
    pub sequence: u64,
}

/// The param buckets of a cluster.
pub struct ParamKv {
    context: jetstream::Context,
    stores: Vec<kv::Store>,
}

impl ParamKv {
    /// Open the buckets, making those that do not exist yet with
    /// `config`. An existing bucket keeps its settings, so `config` applies
    /// only to new ones; one that cannot hold per-key TTLs is updated to,
    /// and one with other replicas is logged.
    pub async fn open(client: async_nats::Client, config: ParamKvConfig) -> BusResult<Self> {
        let context = jetstream::new(client);
        let mut stores = Vec::with_capacity(KV_BUCKETS);
        for i in 0..KV_BUCKETS {
            let wanted = kv::Config {
                bucket: format!("{}-{:02}", config.prefix, i),
                description: "CLASP params".to_string(),
                history: 1,
                storage: if config.memory {
                    StorageType::Memory
                } else {
                    StorageType::File
                },
                num_replicas: config.replicas.max(1),
                limit_markers: Some(MARKER_TTL),
                ..Default::default()
            };
            stores.push(buckets::open(&context, wanted).await?);
        }
        Ok(Self { context, stores })
    }

    /// The bucket names, in bucket order.
    pub fn bucket_names(&self) -> impl Iterator<Item = &str> {
        self.stores.iter().map(|s| s.name.as_str())
    }

    /// Store `value` for `address` unless the bucket holds a newer one.
    /// `ttl`, if any, is the key's time to live from this write.
    pub async fn put_if_newer(
        &self,
        address: &str,
        value: &KvValue,
        ttl: Option<Duration>,
    ) -> BusResult<PutOutcome> {
        let key = kv_key(address)
            .ok_or_else(|| BusError::Publish(format!("no param key for {address}")))?;
        let store = self.store_of(&key);
        let encoded = value
            .encode()
            .ok_or_else(|| BusError::Publish(format!("param origin too long for {address}")))?;
        for _ in 0..CAS_ATTEMPTS {
            let expected = match Self::entry_at(store, &key).await? {
                KvEntry {
                    value: Some(stored),
                    ..
                } if stored == *value => return Ok(PutOutcome::Stored),
                KvEntry {
                    value: Some(stored),
                    ..
                } if !value.is_newer_than(&stored) => return Ok(PutOutcome::Newer(stored)),
                // Older, not a value this version can read, a delete or TTL
                // marker, or nothing: write over it.
                KvEntry { sequence, .. } => sequence,
            };
            match self
                .write(store, &key, encoded.clone(), expected, ttl)
                .await
            {
                Ok(()) => return Ok(PutOutcome::Stored),
                Err(Some(_)) => continue,
                Err(None) => {
                    return Err(BusError::Publish(format!("param write {key} failed")));
                }
            }
        }
        Err(BusError::Publish(format!(
            "param write {key} lost {CAS_ATTEMPTS} races in a row"
        )))
    }

    /// The entry for `address`, to write over with [`put_at`](Self::put_at).
    pub async fn entry(&self, address: &str) -> BusResult<KvEntry> {
        let key = kv_key(address)
            .ok_or_else(|| BusError::Subscribe(format!("no param key for {address}")))?;
        Self::entry_at(self.store_of(&key), &key).await
    }

    /// Store `value` for `address` if its entry is still at `expected`
    /// (see [`entry`](Self::entry)): true if it was stored, false if another
    /// write came first. `ttl`, if any, is the key's time to live from this
    /// write.
    pub async fn put_at(
        &self,
        address: &str,
        value: &KvValue,
        expected: u64,
        ttl: Option<Duration>,
    ) -> BusResult<bool> {
        let key = kv_key(address)
            .ok_or_else(|| BusError::Publish(format!("no param key for {address}")))?;
        let encoded = value
            .encode()
            .ok_or_else(|| BusError::Publish(format!("param origin too long for {address}")))?;
        match self
            .write(self.store_of(&key), &key, encoded, expected, ttl)
            .await
        {
            Ok(()) => Ok(true),
            Err(Some(())) => Ok(false),
            Err(None) => Err(BusError::Publish(format!("param write {key} failed"))),
        }
    }

    async fn entry_at(store: &kv::Store, key: &str) -> BusResult<KvEntry> {
        let entry = store
            .entry(key)
            .await
            .map_err(|e| BusError::Subscribe(format!("param read {key}: {e}")))?;
        Ok(match entry {
            Some(entry) => KvEntry {
                value: (entry.operation == Operation::Put)
                    .then(|| KvValue::decode(&entry.value))
                    .flatten(),
                sequence: entry.revision,
            },
            None => KvEntry {
                value: None,
                sequence: 0,
            },
        })
    }

    /// The value stored for `address`, if any.
    pub async fn get(&self, address: &str) -> BusResult<Option<KvValue>> {
        let Some(key) = kv_key(address) else {
            return Ok(None);
        };
        match self.store_of(&key).entry(key.as_str()).await {
            Ok(Some(entry)) if entry.operation == Operation::Put => {
                Ok(KvValue::decode(&entry.value))
            }
            Ok(_) => Ok(None),
            Err(e) => Err(BusError::Subscribe(format!("param read {key}: {e}"))),
        }
    }

    /// Every value whose key matches `filter` (see [`kv_filter`]) in each
    /// bucket that answered. A bucket that did not answer adds an error and
    /// takes nothing away from the others.
    pub async fn scan(&self, filter: &str) -> Scan {
        let scans = buckets_for(filter)
            .into_iter()
            .map(|bucket| self.scan_bucket(bucket, filter));
        let mut scan = Scan::default();
        for result in futures::future::join_all(scans).await {
            match result {
                Ok(values) => scan.values.extend(values),
                Err(e) => scan.errors.push(e),
            }
        }
        scan
    }

    fn store_of(&self, key: &str) -> &kv::Store {
        // A concrete key's first token is never a wildcard: `*` and `>` in
        // a segment are escaped.
        &self.stores[bucket_of(key).unwrap_or(0)]
    }

    /// Publish `value` to `key` if its last sequence is still `expected`
    /// (0: no message yet). `Err(Some(()))` when another write came first.
    async fn write(
        &self,
        store: &kv::Store,
        key: &str,
        value: Bytes,
        expected: u64,
        ttl: Option<Duration>,
    ) -> Result<(), Option<()>> {
        let prefix = store.put_prefix.as_deref().unwrap_or(&store.prefix);
        let subject = format!("{prefix}{key}");
        let mut headers = HeaderMap::new();
        headers.insert(
            async_nats::header::NATS_EXPECTED_LAST_SUBJECT_SEQUENCE,
            HeaderValue::from(expected),
        );
        if let Some(ttl) = ttl {
            headers.insert(
                async_nats::header::NATS_MESSAGE_TTL,
                HeaderValue::from(ttl.as_secs().max(1)),
            );
        }
        let ack = self
            .context
            .publish_with_headers(subject, headers, value)
            .await
            .map_err(|_| None)?;
        match ack.await {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == PublishErrorKind::WrongLastSequence => Err(Some(())),
            Err(_) => Err(None),
        }
    }

    async fn scan_bucket(&self, bucket: usize, filter: &str) -> BusResult<Vec<KvValue>> {
        let store = &self.stores[bucket];
        let failed = |e: String| BusError::Subscribe(format!("param scan {}: {e}", store.name));
        let consumer = store
            .stream
            .create_consumer(pull::Config {
                deliver_policy: DeliverPolicy::LastPerSubject,
                ack_policy: AckPolicy::None,
                filter_subject: format!("{}{}", store.prefix, filter),
                inactive_threshold: Duration::from_secs(30),
                memory_storage: true,
                ..Default::default()
            })
            .await
            .map_err(|e| failed(format!("consumer: {e}")))?;
        let name = consumer.cached_info().name.clone();
        let pending = consumer.cached_info().num_pending;

        let read = async {
            let mut values = Vec::new();
            if pending == 0 {
                return Ok(values);
            }
            // A pull that finds no responder is made again until the scan
            // times out. The consumer does not take acks, so a message read
            // before stays read and the next pull goes on from there.
            'pull: loop {
                let mut messages = consumer
                    .messages()
                    .await
                    .map_err(|e| failed(format!("pull: {e}")))?;
                while let Some(message) = messages.next().await {
                    let message = match message {
                        Ok(message) => message,
                        Err(e) if e.kind() == MessagesErrorKind::NoResponders => {
                            tokio::time::sleep(NO_RESPONDERS_BACKOFF).await;
                            continue 'pull;
                        }
                        Err(e) => return Err(failed(format!("message: {e}"))),
                    };
                    let remaining = message.info().map(|i| i.pending).unwrap_or(0);
                    let marker = message
                        .headers
                        .as_ref()
                        .is_some_and(|h| h.get(KV_OPERATION_HEADER).is_some());
                    if !marker {
                        if let Some(value) = KvValue::decode(&message.payload) {
                            values.push(value);
                        }
                    }
                    if remaining == 0 {
                        break;
                    }
                }
                return Ok(values);
            }
        };
        let result = tokio::time::timeout(SCAN_TIMEOUT, read)
            .await
            .unwrap_or_else(|_| Err(failed("timed out".to_string())));
        let _ = store.stream.delete_consumer(&name).await;
        result
    }
}

#[cfg(test)]
#[path = "param_kv/keys_tests.rs"]
mod keys_tests;

#[cfg(test)]
#[path = "param_kv/tests.rs"]
mod tests;
