# CLASP + DefraDB

DefraDB is a peer-to-peer document database that syncs documents between nodes with Merkle CRDTs. Six crates connect it to CLASP. This page describes the crates and the decisions behind them, for people who work on them. To use DefraDB with a relay, read [docs/defra](docs/defra/README.md).

| You want | Crate | In the relay |
|---|---|---|
| Params kept in DefraDB, shared by the pods of a cluster | `clasp-state-defra` | `--state-backend defra --defra-url URL` |
| A history of SETs and PUBLISHes you can query with GraphQL | `clasp-journal-defra` | `--journal FILE --journal-backend defra --defra-url URL` (the file is not used) |
| Documents as CLASP addresses, both ways | `clasp-defra-bridge` | library only |
| Device identities in DefraDB | `clasp-registry-defra` | library only |
| Configurations in DefraDB | `clasp-config-defra` | library only |
| DefraDB sync messages over CLASP | `clasp-defra-transport` | library only, experimental |

What to expect:

- Writes reach DefraDB in the background. Those still waiting when a relay is killed are lost.
- A relay sees what another relay wrote at its next sync (every 5 seconds by default). For changes delivered at once, run a [cluster](docs/deployment/cluster.md).
- A relay restores params from the journal only when it starts.
- The relay does not trim a DefraDB journal: `--journal-max-entries` applies only to SQLite.
- If you do not already use DefraDB, a [snapshot file or the SQLite journal](docs/server/persistence.md) is simpler.

## The Six DefraDB Crates

### clasp-journal-defra

The foundation. Implements CLASP's `Journal` trait against DefraDB's HTTP/GraphQL API via `reqwest`. Handles schema provisioning (`POST /api/v0/collections` with SDL), GraphQL mutation building, retry with exponential backoff (3 retries, 100ms base), and connection timeouts (10s request, 5s connect).

Every other DefraDB crate depends on the `DefraClient` exported by this crate.

DefraDB nodes that are peered replicate the journal between them.

```rust
use clasp_journal_defra::DefraJournal;
use clasp_journal::Journal;

let journal = DefraJournal::connect("http://localhost:9181").await?;
journal.append(entry).await?;
let history = journal.query("/lights/**", None, None, Some(100), &[]).await?;
```

### clasp-state-defra

A write-through cache backed by DefraDB.

`get` and `set` work on an in-memory cache and do not wait for the network. Writes go into a bounded write-back queue that keeps the latest write per address and flush asynchronously to DefraDB via a background worker. A separate sync task (`start_sync`) polls DefraDB for remote changes and merges them into the local cache using revision comparison.

The relay uses it with `--state-backend defra --defra-url ...` (feature `defra-state`). In a cluster every pod points at the same DefraDB; writes are ordered by `(revision, origin)` with wall-clock revisions, as described in [docs/defra/state-store.md](docs/defra/state-store.md#conflict-resolution).

```rust
use clasp_state_defra::{DefraStateStore, DefraStateConfig};
use clasp_core::Value;

let store = DefraStateStore::new("http://localhost:9181", DefraStateConfig::default()).await?;
let _writer = store.start_writer();

// In memory, no network
store.set("/synth/osc1/freq", Value::Float(440.0), "session-1", None, false, false, None)?;
let freq = store.get("/synth/osc1/freq"); // Some(Float(440.0))
```

Configuration knobs via `DefraStateConfig`:
- `max_cache_size`: default 10,000 params
- `sync_interval`: default 5 seconds
- `preload`: load all state from DefraDB on startup
- `write_batch_size`: default 100 queued writes taken by the worker at a time (each is still its own DefraDB request)
- `max_pending_writes`: default 100,000 distinct addresses waiting to be written

### clasp-defra-bridge

Bidirectional signal bridge. Maps DefraDB documents to CLASP addresses:

```
/defra/{collection}/{docID}          whole document
/defra/{collection}/{docID}/{field}  specific field
```

A `DefraWatcher` polls DefraDB for document changes and emits CLASP signals. A `DefraWriter` subscribes to `/defra/**` on the CLASP router and writes incoming signals back to DefraDB. The bridge records each address it writes in an `OriginTracker` (5 s window by default), but the watcher does not check it yet, so a value written from CLASP comes back to CLASP at the next poll.

A CLASP client can subscribe to document changes this way. They arrive at the watcher's poll interval (500 ms by default).

```rust
use clasp_defra_bridge::{DefraBridge, SignalSender, SignalReceiver};

let bridge = DefraBridge::new("http://localhost:9181", vec!["SensorData".into()])
    .with_echo_ttl(Duration::from_secs(10));

bridge.run(sender, receiver, shutdown).await?;
```

Uses trait injection (`SignalSender`, `SignalReceiver`) instead of depending on `clasp-client` directly. Testable with mocks.

### clasp-defra-transport

Tunnels DefraDB P2P sync over CLASP transports. DefraDB uses LibP2P, which has limited browser support. CLASP has WebSocket, WebRTC and WASM clients.

This crate wraps DefraDB sync messages as `TunnelMessage` variants:

| Message | Purpose |
|---------|---------|
| `SyncRequest` | Request sync for a collection |
| `DagBlock` | Transfer an IPLD DAG node |
| `HeadUpdate` | Notify of new document commit |
| `BlockAck` | Acknowledge received blocks |
| `PeerInfo` | Exchange peer capabilities |
| `QueryForward` | Forward GraphQL query to peer |
| `QueryResponse` | Return query results |

Address namespace: `/defra/sync/{peer_id}/{collection}`

Experimental: the crate defines and encodes the messages and tracks peers. A received `DagBlock` is acknowledged but not written to the local DefraDB, and no relay or client uses the crate yet.

### clasp-registry-defra

Stores CLASP entity identity records (devices, users, services, routers) in DefraDB. Implements the `EntityStore` trait. Device registrations, status changes, and revocations replicate between peered DefraDB nodes.

```rust
use clasp_registry_defra::DefraEntityStore;
use clasp_registry::EntityStore;

let store = DefraEntityStore::connect("http://localhost:9181").await?;
store.create(&entity).await?;
store.update_status(&entity_id, EntityStatus::Revoked).await?;
```

### clasp-config-defra

Stores router, connection, bridge, and rule configurations in DefraDB. Enables:

- P2P config sync between team members via Merkle CRDTs
- Version history via DefraDB's Merkle DAG (time-travel queries)
- Snapshot management (capture/restore full config state)
- JSON import/export (compatible with file-based config)
- DID-based owner field for access control

```rust
use clasp_config_defra::{DefraConfigStore, RouterConfig};

let store = DefraConfigStore::new("http://localhost:9181").await?;
store.save_router(&config).await?;
let snapshot = store.export_json().await?;
```

## Supporting Crate: clasp-identity

One Ed25519 keypair produces three interoperable identity formats:

- **CLASP EntityId**: `clasp:<base58>` (compatible with clasp-registry)
- **W3C DID**: `did:key:z6Mk...` (Ed25519 multicodec + base58btc)
- **libp2p PeerID**: `12D3KooW...` (protobuf + identity multihash + base58btc)

No libp2p dependency. PeerID encoding implemented manually.

```rust
use clasp_identity::Identity;

let id = Identity::generate();
println!("{}", id.entity_id()); // clasp:3vQB7B...
println!("{}", id.did());       // did:key:z6Mk...
println!("{}", id.peer_id());   // 12D3KooW...
```

## Test Infrastructure

### Docker Compose (2-node DefraDB cluster)

```bash
cd tests/defra
bash setup.sh    # starts nodes, provisions 8 schemas, sets up bidirectional P2P replication
bash teardown.sh # stops and cleans up
```

### E2E Sync Tests

Verify end-to-end state propagation across two DefraDB nodes:

1. `test_journal_sync`: write journal entry on node 1, read from node 2 after P2P sync
2. `test_state_store_sync`: set param via DefraStateStore on node 1, verify on node 2
3. `test_config_sync`: save router config on node 1, load from node 2

Each test waits 3 to 4 seconds for DefraDB to replicate on a local Docker network.

## Architecture Decisions

### ADR-001: HTTP/GraphQL for DefraDB communication
DefraDB is Go, CLASP is Rust. HTTP/GraphQL is the cleanest boundary: no CGO, no build complexity. Journal append is fire-and-forget async, so latency is acceptable.

### ADR-002: Sequence numbers are router-local
DefraDB documents get CIDs, not sequential IDs. Local AtomicU64 counter initialized from max(seq) on startup. Cross-router sync uses DefraDB's native Merkle CRDT replication.

### ADR-003: Pattern matching simplification
CLASP uses `*` (one segment) and `**` (multi-segment) wildcards. DefraDB `_like` only supports `%`. Both map to `%` for journal queries, which can select too much (`%` also crosses `/`), so the journal then keeps only the entries CLASP's own matcher accepts.

### ADR-004: No cyclic re-export
`clasp-journal-defra` is standalone, not a feature flag on `clasp-journal`. Avoids cyclic dependency.

### ADR-005: Bridge uses trait injection
`SignalSender` and `SignalReceiver` traits, not direct `clasp-client` dependency. Enables mock-based unit testing.

### ADR-006: Write-through cache
DashMap for reads and writes in memory. A bounded, per-address coalescing write-back queue and a background worker for async DefraDB writes (before 5.0 it was an unbounded channel, which a slow DefraDB could grow without limit). CLASP conflict strategies (LWW, Max, Min, Lock) enforced in CLASP layer; DefraDB stores resolved results.

### ADR-007: Timestamps stored as seconds
DefraDB `Int` is 32-bit signed. CLASP timestamps (microseconds) are divided by 1,000,000 for storage and multiplied back on read. Valid until 2038. If DefraDB adds Int64, migrate to microsecond precision.

## DefraDB API Notes

Verified against the DefraDB `latest` Docker image (2026-03). CI and the Marketplace setup pin DefraDB 1.2.0.

- Schema provisioning: `POST /api/v0/collections` with raw SDL body (`Content-Type: text/plain`)
- Create mutation: `add_X` (not `create_X`)
- Delete mutation: `delete_X(docID: "...")` (singular, not `docIDs`)
- Upsert: `upsert_X(filter: {...}, add: {...}, update: {...})`
- Health check: `GET /health-check` returns `"Healthy"`
- `@index` directive works in SDL for secondary indexes
- Array fields (`[String]`) supported in schemas
- P2P replication: `defradb client p2p replicator add -c CollectionName <multiaddr>`
