---
title: State Store
description: Write-through cache with DefraDB persistence and P2P sync
order: 3
---

# State Store

The `clasp-state-defra` crate provides a persistent state store that preserves CLASP's sub-100us signal routing performance.

## How It Works

```
SET /lights/brightness 0.8
         |
         v
    +---------+
    | DashMap  |  <-- hot path: sub-100us, synchronous
    | (cache)  |
    +---------+
         |
         | (async, non-blocking)
         v
    +---------+
    | DefraDB |  <-- persistence: async background worker
    | (store) |
    +---------+
         |
         | (Merkle CRDTs, automatic)
         v
    +---------+
    | DefraDB |  <-- replication: peer-to-peer sync
    | (peer)  |
    +---------+
```

1. `set()` updates the DashMap immediately (synchronous, sub-100us)
2. The write goes into a write-back queue that keeps only the latest write per address, so a fast-changing parameter costs one pending write, not one per change. The queue holds at most `max_pending_writes` addresses; past that the oldest pending write is dropped (its later value, if any, is still written).
3. A background worker writes the queued params to DefraDB one address at a time (a read, then an add or update)
4. DefraDB replicates to peers via Merkle CRDTs
5. A sync worker polls DefraDB for remote changes and merges them into the cache

## In the relay

The relay uses this store when started with `--state-backend defra` (build with the `defra-state` feature):

```bash
clasp-relay --state-backend defra --defra-url http://defradb:9181
```

Parameter state then survives relay restarts. In a [cluster](../deployment/cluster.md), point every pod at the same DefraDB: each pod reads and writes one durable store, the signal bus carries changes between pods at once, and the sync worker catches up any change a pod missed on the bus.

## Usage

```rust
use clasp_state_defra::{DefraStateStore, DefraStateConfig};
use clasp_core::Value;
use std::time::Duration;

let config = DefraStateConfig {
    max_cache_size: Some(10_000),
    sync_interval: Duration::from_secs(5),
    preload: true,           // load all state from DefraDB on startup
    ..Default::default()
};

let store = DefraStateStore::new("http://localhost:9181", config).await?;
let _writer = store.start_writer();

// Pull changes other nodes made, every `sync_interval`. Without this the store
// sees them only at startup. Stops when `stop` is dropped or set to true.
let (stop, stopped) = tokio::sync::watch::channel(false);
let _sync = store.start_sync(stopped);

// Synchronous hot path
store.set("/synth/osc1/freq", Value::Float(440.0), "session-1", None, false, false, None)
    .expect("not locked by another writer");
let freq = store.get("/synth/osc1/freq"); // Some(Float(440.0))

// Pattern matching
let all_synth = store.get_matching("/synth/**");

// Flush pending writes
store.flush().await?;

// Cache statistics
let stats = store.cache_stats();
println!("cached: {}, pending: {}", stats.cached_params, stats.pending_writes);
```

## Configuration

| Field | Default | Description |
|-------|---------|-------------|
| `max_cache_size` | 10,000 | Maximum cached params (LRU eviction from cache, not DefraDB) |
| `sync_interval` | 5 seconds | How often to poll DefraDB for remote changes |
| `preload` | true | Load all state from DefraDB into cache on startup |
| `write_batch_size` | 100 | Queued writes the worker takes at a time (each is still its own request) |
| `max_pending_writes` | 100,000 | Most distinct addresses waiting to be written while DefraDB is slow or unreachable |

## Conflict Resolution

CLASP's conflict strategies (LWW, Max, Min, Lock, Merge) are enforced in the CLASP layer before writing to DefraDB.

**One relay.** Revisions count 1, 2, 3 per address, and the write-back overwrites the DefraDB row.

**A cluster** (pods on a signal bus). A write gets the revision `max(current + 1, wall clock in microseconds)` and the writing pod's id as its origin. The bus, the sync worker and the write-back all apply one rule: the higher `(revision, origin)` wins, comparing origins only when revisions are equal. Once every pod has seen a write, all of them hold the same winner, and a pod holding a lower pair does not overwrite a higher row in DefraDB.

Limits in a cluster:

- Revisions follow wall clocks, so keep pod clocks synchronized. If two pods' clocks differ by more than the time between their writes, the pod with the faster clock wins.
- Locks are per pod. A lock taken on one pod does not stop a write on another.
- The write-back reads the row and then updates it, not as one atomic step, so two pods flushing the same address at the same moment can leave the lower write in DefraDB until the higher pod flushes that address again.
- A pod with no subscriber for an address gets no bus messages for it and holds a stale copy until the sync worker brings the row in.

## Crash Recovery

With `preload: true`, the store loads all state from DefraDB when `DefraStateStore::new()` is called. No separate recovery step needed: the constructor handles it. If that load fails, the store logs a warning and starts with an empty cache.

## Timestamps

CLASP uses microsecond timestamps internally. DefraDB stores timestamps as seconds (Int32 limitation). Conversion is automatic and transparent. Sub-second precision is lost in DefraDB but preserved in the in-memory cache.
