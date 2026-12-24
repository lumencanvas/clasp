---
title: State Management
description: How CLASP tracks, resolves, and syncs parameter state
order: 2
---

# State Management

Every Param signal creates state that CLASP tracks with revisions, timestamps, and conflict resolution. Late-joining clients receive a snapshot of current state so they never miss the current value. This page covers how state is stored, read, updated, and evicted.

## How State Works

When a client sends a SET message, the router creates or updates a `ParamState` entry. Each entry tracks:

| Field | Type | Description |
|-------|------|-------------|
| `value` | any | Current value (float, int, string, bool, array, map, bytes, null) |
| `revision` | u64 | Increases on every accepted write (see below) |
| `writer` | string | Session ID of the last client to write this param. The router sends it only to that client; other clients get no `writer`, so no client learns another session's id. |
| `timestamp` | u64 | Microsecond timestamp of last write |
| `last_accessed` | u64 | Microsecond timestamp of last access, used for TTL eviction. The router updates it only on a write. |
| `strategy` | ConflictStrategy | How concurrent writes are resolved (LWW on a router) |
| `lock_holder` | string or null | Session ID holding exclusive lock, if any |
| `meta` | object or null | Optional metadata: unit, range, default value |
| `ttl` | u32 or null | Per-message TTL override (see TTL and Eviction below) |
| `origin` | string or null | In a cluster, the pod id of the relay that minted the current revision; it breaks ties between equal revisions. `null` on a single relay |

On a single relay, revisions start at 1 and increment by 1 on every accepted write. In a [cluster](../deployment/cluster.md#parameters-and-revisions) (relays sharing a NATS signal bus), a write gets the revision `max(current + 1, wall clock in microseconds)` instead, so revisions jump by large steps, and the writing pod's id is stored as `origin`; the higher `(revision, origin)` wins on every pod. Either way revisions never decrease, which gives every subscriber an unambiguous ordering of writes to a given address.

## Reading State

There are three ways to read param state:

**On-demand read**: request the current value at any time:

```javascript
const value = await client.get('/lights/room1/brightness');
```

```python
value = await client.get('/lights/room1/brightness')
```

**Live subscription**: receive updates as they happen:

```javascript
client.on('/lights/room1/brightness', (value) => {
  console.log(`brightness: ${value}`);
});
```

```python
@client.on('/lights/room1/brightness')
def on_brightness(value, address):
    print(f"brightness: {value}")
```

**Wildcard subscription**: subscribe to multiple params at once:

```javascript
client.on('/lights/*/brightness', (value, address) => {
  console.log(`${address}: ${value}`);
});
```

## Late-Joiner Sync

When a client subscribes to a pattern, the router immediately sends a SNAPSHOT message containing the current value, revision, writer, and timestamp for every matching param. This means new clients start with the correct state without any extra coordination. The router also sends one SNAPSHOT of every param right after WELCOME; with authentication on, it holds only the params the client's token may read. A relay in a cluster sends it empty unless started with `--welcome-snapshot full`.

The snapshot contains a `ParamValue` for each matching address:

```
SNAPSHOT {
  params: [
    { address: "/lights/room1/brightness", value: 0.75, revision: 12, writer: "session-abc", timestamp: 1708531200000000 },  // written by this client
    { address: "/lights/room2/brightness", value: 0.50, revision: 3, timestamp: 1708531190000000 },  // written by another client
  ]
}
```

After the snapshot, the client receives live updates for any further writes.

In a [cluster](../deployment/cluster.md#late-joiners) with in-memory state, a pod with no earlier interest in the pattern fetches values held by other pods when the client subscribes. Those arrive as SETs right after the snapshot.

## Conflict Resolution

When multiple clients write to the same param concurrently, the state store applies a conflict resolution strategy. The strategy is a field of each param in `clasp-core`'s store (`ParamState::with_strategy`) and defaults to LWW. Neither the protocol nor the relay can set it, so every param on a router is LWW.

| Strategy | Behavior | Use Case |
|----------|----------|----------|
| `lww` | Last Write Wins: the last write to reach the router wins (default) | General-purpose params |
| `max` | Keep the maximum numeric value, reject lower | Bidding, high-score |
| `min` | Keep the minimum numeric value, reject higher | Auction floor, threshold |
| `lock` | Only the lock holder can write | Exclusive device control |
| `merge` | Accept all writes, application handles merge | Collaborative editing |

For `max` and `min`, a write whose value and the stored one are not both ints or both floats falls back to LWW behavior. A refused write gets ERROR 400.

**Optimistic concurrency**: a SET can say which revision it is based on. If another write came first, the router refuses it instead of overwriting:

```javascript
let revision;
client.on('/lights/room1/brightness', (value, address, meta) => {
  revision = meta?.revision; // needs a 5.0 relay
});

// Later: write only if the param is still at the revision we saw
client.set('/lights/room1/brightness', 0.8, { revision });
```

A refused write gets ERROR 400 (`Revision conflict`). `set()` does not wait for the answer, so it does not throw: the JavaScript client logs the error and keeps it for `client.getLastError()`. `onError` is not called for it.

## Locks

Locks provide exclusive write access to a param. When a lock is held, only the lock holder can update the value or release the lock. Other writers, with `unlock` or without, receive a `LockHeld` error (ERROR 401), which does not say which session holds the lock.

```javascript
// Take the lock
client.set('/lights/room1/brightness', 0.5, { lock: true });

// Only this client can write now
client.set('/lights/room1/brightness', 0.8);

// Release it
client.set('/lights/room1/brightness', 0.8, { unlock: true });
```

To know whether you got the lock, look for an error after a moment:

```javascript
client.clearError();
client.set('/lights/room1/brightness', 0.5, { lock: true });
setTimeout(() => {
  const refused = client.getLastError()?.code === 401;
}, 200);
```

```rust
client.set_locked("/lights/room1/brightness", 0.5).await?;
client.set_unlocked("/lights/room1/brightness", 0.8).await?;
```

The Python client has no lock or revision option. A lock covers one address, not what is under it. [`locks.js`](https://github.com/lumencanvas/clasp/blob/main/examples/js/locks.js) is a working example.

A lock ends when its holder sets the param with `unlock`, or when the holder's session ends: it disconnects, times out, or is closed by the router. A client that reconnects has a new session, so it must take the lock again. (With the DefraDB state backend a lock lasts until the param expires.)

In a cluster of relays a lock is held on the relay its holder is connected to, unless the address is under `--strict-params`: then it holds on every relay (see [Strict params](../deployment/cluster.md#strict-params)).

Use locks when a single controller needs exclusive access to a device: for example, one lighting console controlling a fixture without interference from other clients.

## TTL and Eviction

Params expire after a configurable Time-To-Live (TTL), counted from their last write. The default TTL is 1 hour (3600 seconds).

The router looks for expired params once a minute, so one can stay up to a minute longer than its TTL, and `get` still returns it until then. Subscribers are not told when a param expires: their last value stays what it was. If others must know, set the param to `null`, or send a heartbeat as in [Two Browser Tabs](../getting-started/two-browser-tabs.md#noticing-that-a-player-left).

**Router configuration:**

| Flag | Description | Default |
|------|-------------|---------|
| `--param-ttl <seconds>` | Set param TTL | 3600 (1 hour) |
| `--no-ttl` | Disable TTL expiration entirely | Off |
| `--max-params <count>` | Maximum number of params in the store (`0` = no limit) | 100,000 |
| `--max-state-bytes <size>` | Maximum bytes the params hold, an estimate of their memory (`0` = no limit; `K`, `M`, `G` suffixes) | 256M |

These are the relay's flags and defaults. A router embedded in your own code takes the same limits from `StateStoreConfig` (`max_params`, `max_bytes`); its defaults are 10,000 params and 128 MiB.

### Per-Message TTL

Individual SET messages can override the router's default TTL by setting the `has_ttl` flag (bit 4) in the message flags and appending a `ttl:u32` field. This lets clients control expiry on a per-param basis without changing the router configuration.

The TTL field encodes both the duration and the expiry mode in a single u32:

| Mode | Bit 31 | Behavior |
|------|--------|----------|
| Sliding | `0` | TTL resets on every write. The param expires after the given duration without a write. |
| Absolute | `1` | TTL counts down from the last write. The param expires after the given duration however often it is read. |

The router does not count a GET or a snapshot as an access, so on a router both modes expire a param the same time after its last write.

Bits 30-0 hold the duration in seconds. A value of `0` means "never expires": the param is exempt from TTL eviction entirely.

When the `has_ttl` flag is not set, the param keeps the TTL an earlier SET gave it, or else the router's default (`--param-ttl`). A per-message TTL replaces the previous TTL for that param: it does not stack.

```javascript
// Sliding TTL: expire after 30 seconds without a write
client.set('/session/cursor', { x: 100, y: 200 }, { ttl: 30 });

// Absolute TTL: expire 60 seconds after this write, even if it is read
client.set('/alerts/temp-warning', 'high', { ttl: 60, absolute: true });

// Never expire
client.set('/config/version', '2.1.0', { ttl: 0 });
```

```python
# Sliding TTL (default mode)
await client.set('/session/cursor', {'x': 100, 'y': 200}, ttl=30)

# Absolute TTL
await client.set('/alerts/temp-warning', 'high', ttl=60, absolute=True)
```

When a write would take the store past either limit, the router evicts params to make room. It evicts from the namespace (the address's first segment, `/chat` for `/chat/room/1`) holding the most bytes, so a client writing many or large values to its own namespace evicts its own params before anyone else's. Within that namespace the configured strategy picks the param:

| Strategy | Behavior |
|----------|----------|
| LRU (default) | Evict the least recently accessed param (on a router, the least recently written) |
| OldestFirst | Evict the param with the oldest write timestamp |
| RejectNew | Evict nothing; refuse the write with an `AtCapacity` error |

The param being written is never evicted to make room for itself. A single value larger than the byte limit is refused. Reading never evicts. The store is split into 16 shards by address and each holds a sixteenth of each limit, so the namespace rule applies within a shard.

## Persistence

By default, state is held in memory and lost on router restart. For durable state, enable persistence:

| Flag | Description |
|------|-------------|
| `--persist ./state.json` | Save param snapshots to a JSON file, restored on restart |
| `--journal ./journal.db` | Write a full event journal for replay |
| `--state-backend defra` | Keep param state in DefraDB at `--defra-url` (relay built with the `defra-state` feature). It survives restarts, and in a cluster every pod shares one store. See [DefraDB State Store](../defra/state-store.md) |
| `--state-backend kv` | Keep param state in NATS JetStream key-value buckets (needs `--nats-url`, NATS 2.11+, the `nats` feature). It survives restarts, and every pod of a cluster reads the same buckets. A pod keeps in memory only what its subscribers may need (`--param-cache-keep`). See [Parameters in NATS](../deployment/cluster.md#parameters-in-nats) |

With a journal, a REPLAY message (`0x24`) asks for past SETs and PUBLISHes on a pattern within a time range; the router sends up to 1000 of them back as ordinary SET and PUBLISH messages, only those the session may read. The clients do not wrap REPLAY yet. Admins can also read the journal over HTTP at `/api/journal/*` on the relay's admin port.

For Events a subscriber missed while offline, use [Event replay](./replay.md): a relay started with `--replay-pattern` logs them, and a subscription with `resume` picks up where it left off.

## Next Steps

- [Addressing](./addressing.md): path hierarchy and wildcard patterns for subscriptions.
- [Bundles](./bundles.md): grouping multiple state changes into atomic operations.
- [Signal Types](./signals.md): the 5 signal types and their relationship to state.
