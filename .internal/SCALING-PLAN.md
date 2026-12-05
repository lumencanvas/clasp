# CLASP Scaling Plan

**Goal:** Take the relay from a single-process router that crashes under sustained load to a symmetric cluster that scales horizontally by adding identical pods, without losing the zero-dependency single-binary path.

**Status (2026-12-04):** Phases 0 to 5 are built on branch `relay-scaling` (not merged, no PR), and both Phase 5 gates pass. What is left after the plan is listed in `.internal/ROADMAP.md`. Each phase section below ends with a "Built" note recording what shipped and where it deliberately differs from the plan. The plan text itself was verified against commit `a78a96e` (2026-04-05); line references in it are historical.

**Measured 2026-12-05, single node, 4.5.0 router versus the branch.** Release builds of `clasp-router` with only the `websocket` feature, `max_sessions` raised, load generator and router on the same 8-core Mac (so the machine, not the router, sets the ceiling). Subscribers on `/load/**`, publishers emitting events stamped with send time; latencies are power-of-two bucket upper bounds.

| Load | Router | Delivered | p50 | p99 | max | RSS |
|---|---|---|---|---|---|---|
| 200 subs, 1,000 events/s (200k deliveries/s) | 4.5.0 | 100% | 2 ms | 16 ms | 90 ms | 11 MB |
| | branch | 100% | 2 ms | 4 ms | 12 ms | 11 MB |
| 500 subs, 2,000 events/s offered (about 1M deliveries/s, saturates the box) | 4.5.0 | 100% of 1,805 events/s | 262 ms | 2.1 s | 2.1 s | 28 MB |
| | branch | 100% of 1,957 events/s | 33 ms | 262 ms | 387 ms | 28 MB |
| 2,000 subs, 100 events/s (200k deliveries/s) | 4.5.0 | 100% | 16 ms | 66 ms | 112 ms | 56 MB |
| | branch | 100% | 16 ms | 33 ms | 72 ms | 52 MB |

Also seen: past `max_sessions`, a 4.5.0 router leaves the new client's connect hanging; the branch refuses it at once. Neither number is a published capacity figure: a dedicated client machine and a tuned host (see deployment tuning) are needed for that. Harness: `clasp-e2e/src/bin/fanout_load.rs` (`--bin fanout-load`).

This document supersedes the earlier draft scaling plan. The "Corrections applied" section records what changed from that draft and why, so the reasoning is not lost.

---

## Corrections applied to the draft

These are the places the earlier draft was wrong or incomplete, verified against source and against how comparable systems actually work.

1. **The 64KB failure is a config ceiling, not a decode path.** `WebSocketConfig` defaults `max_message_size: 64 * 1024` at `crates/clasp-transport/src/websocket.rs:52`. A 64KB payload plus framing exceeds the limit and the frame is rejected. The fix is to make this configurable, raise the default to a sane value, and return a defined error to the client when exceeded. Do not go hunting in the codec.

2. **The match-cache item must not cite EMQX.** EMQX uses a topic trie plus a separately replicated routing table. It does not keep a per-message match cache. A concrete-address-to-subscriber-set cache is still a legitimate optimization, but it is a liability under high subscribe/unsubscribe churn because every membership change invalidates entries. Build it only if the Phase 1 bench shows the trie walk is still hot after sharding, on a repeated-hot-address workload. Do not build it speculatively.

3. **The globstar `/**` correctness bug is unaddressed.** The stress report (`clasp-e2e/STRESS_TEST_REPORT.md`, 2026-01-25) lists `/**` matching as broken. That is in the same file Phase 1A wants to shard (`crates/clasp-router/src/subscription.rs`). Verify the current status with a test before sharding. The draft said "preserve the existing partial-wildcard verify-pattern logic," which would preserve the bug if it still exists. Correctness first, then shard.

4. **Tasks-per-connection is confirmed at 3, so 1D is valid but low priority.** The router spawns one connection task (`crates/clasp-router/src/router.rs:1004`); the WebSocket transport spawns a write-drain loop (`websocket.rs:198` and `:432`) and a socket-read loop (`websocket.rs:211` and `:445`). Merging read-and-process changes backpressure semantics (a slow handler would apply backpressure to the socket). 1D is the lowest-value, highest-risk Phase 1 item. Do it last, only if the bench proves task count is the bottleneck.

5. **Write batching (1G) is the highest-value Phase 1 item after the locks, and the current path confirms why.** The write loop does `write.send(msg).await` per message (`websocket.rs:201`), and `Sink::send` flushes on every call. Batching means drain all queued frames, `feed()` each, then one `flush()`. Prioritize this above the match cache and the task merge.

6. **Signal types include Timeline.** The draft listed Param, Event, Stream, Gesture. The enum at `crates/clasp-core/src/types.rs` also has Timeline. The drop policy must account for it (treat like Stream: keep the real-time tail).

7. **Minor:** BLE and serial transports use buffer 100, not 1000 (does not affect the WebSocket path). A `defra` Cargo feature already exists but only gates `clasp-journal-defra`, not `clasp-state-defra`. There is no `nats` or `redis` feature yet.

---

## Current state (verified against the codebase)

Single-node correctness and stability problems, from `clasp-e2e/STRESS_TEST_REPORT.md`:

- The server crashes or becomes unresponsive after roughly 2 minutes of sustained load.
- Payloads of 64KB and larger silently fail (the `max_message_size` ceiling, see correction 1).
- The `/**` globstar subscription pattern fails to match (see correction 3).
- Connection resets under load without graceful handling.
- There is no accept-side backpressure or rate-limiting feedback under load.
- Baseline throughput in the controlled tests is in the low hundreds of messages per second, which is an artifact of the test client's ack-roundtrip pattern, not the real ceiling. The crash is the real bug.

Two single-process bottlenecks confirmed in source:

- `crates/clasp-router/src/state.rs:67` holds `params: RwLock<StateStore>`. Every SET serializes through one writer lock. (`signals` and `listeners` next to it are already `DashMap`.)
- `crates/clasp-router/src/subscription.rs:308` holds `inner: RwLock<TrieInner>`. Every subscribe, unsubscribe, and pattern match serializes through one lock over a single segment trie plus a `HashMap<(SessionId, u32), Subscription>`.

What already exists and must not be rebuilt:

- Per-connection bounded mailboxes. Every transport maps `TrySendError::Full` to `TransportError::BufferFull` (`websocket.rs:110`). WebSocket/TCP/QUIC default to 1000 slots, BLE/serial to 100.
- Drop accounting. `Session` (`crates/clasp-router/src/session.rs`) tracks `drops_in_window`, `total_drops`, the drop window, `record_drop()`, `check_rate_limit()`, and `messages_per_second()`. `try_send_with_drop_tracking_sync` (`crates/clasp-router/src/handlers/mod.rs:226`) emits a 503 overflow notification.
- Off-hot-path fanout. `broadcast_to_subscribers` (`handlers/mod.rs:272`) collects session handles in one DashMap pass, releases locks, then spawns the send loop above `CONCURRENT_BROADCAST_THRESHOLD = 10` (`handlers/mod.rs:223`).
- A durable, distributed state layer: `clasp-state-defra` (write-through DashMap cache, async flush to DefraDB, CRDT multi-node convergence). Built and tested but NOT wired into the router. Its write queue is `mpsc::unbounded_channel` (`crates/clasp-state-defra/src/store.rs:99` and `:708`), a memory-blowup risk under sustained writes.
- A queryable history layer: `clasp-journal-defra`.
- Router-to-router federation: `clasp-federation` (~1,218 lines). Namespace-partitioned hub/leaf/mesh forwarding with origin-based loop prevention.

The gap between what exists and "scalable":

- DefraDB solves durable, eventually-consistent Param state across nodes. It does NOT carry real-time Event, Stream, Gesture, or Timeline signals across nodes. Its sync is poll-based (5s default `sync_interval`), so it cannot be the cross-node fanout path for ephemeral signals.
- Federation scales by partitioning the address space across routers. It is the right tool for geographic or organizational links, not symmetric horizontal scaling. Mesh mode is O(N squared) connections, and namespace-conflict detection assumes partitioned namespaces, not shared ones.
- The two global locks cap single-node throughput regardless of any multi-node work.

---

## Target architecture

A symmetric cluster of identical router pods behind an L4 or L7 load balancer. Any pod accepts any connection. Three shared concerns, each behind a trait so the single-binary zero-dependency default stays intact:

1. Durable, distributed Param state and history: DefraDB, via `clasp-state-defra` and `clasp-journal-defra`. CRDT convergence handles cross-pod Param agreement. Late-joiner SNAPSHOTs read from the local converged cache.
2. Real-time cross-pod fanout for Event, Stream, Gesture, Timeline, and immediate Param-change propagation: a signal bus. NATS is the recommended backend. Map the CLASP address hierarchy onto NATS subjects. The bus does cross-node topic matching natively, so a pod only runs its local trie against its own connections.
3. Session presence and point-to-point routing: a presence registry mapping `session_id` to `pod_id` with TTL heartbeat. NATS JetStream KV (NATS >= 2.11, see appendix) or Redis behind the same trait.

Federation stays a separate feature for cross-region and cross-organization links. A federated topology becomes a link between clusters, not between single nodes.

The default build links none of NATS, DefraDB, or Redis. `LocalSignalBus`, the in-memory sharded state store, and a no-op presence layer keep the single binary and the WASM target working with no external services. The cluster backends are Cargo features.

### Load balancer reality for long-lived WebSockets

Behind an L4 or L7 balancer, WebSocket connections are long-lived, so the balancer needs connection stickiness (L4 by 4-tuple, L7 by sticky cookie) and graceful pod drain coordinated with the balancer health check. When a client reconnects to a different pod, its SNAPSHOT reads that pod's local converged cache, which may be cold on a freshly started pod. Phase 4 covers session takeover; the cold-pod read path must warm from DefraDB before serving authoritative reads.

### DefraDB is a multiplier, not a dependency

Single-instance capacity comes from Phases 0 and 1, which contain no DefraDB code. Of the six phases, only Phase 2 touches DefraDB, and it is feature-gated and optional. Build with `defra` off and a single instance handles the same connections at the same throughput, minus persistence across restart and the cross-node state path. Because `clasp-state-defra` is a write-through cache, enabling it does not slow the sub-100us get and set; durability and convergence happen off the hot path.

---

## Backward compatibility

Phases 0 and 1 are transparent: same wire protocol, same API. Existing deployments get stability and throughput on upgrade with no action. Phases 2 through 5 are off-by-default Cargo features, so single-binary users are untouched.

One behavior change to document: dropping the per-connection buffer default from 1000 to 256 (item 1C) changes how much bursty traffic a slow consumer absorbs before overflow. Keep it configurable and document the changed default, or an existing bursty-but-not-sustained deployment will see new drops after upgrading.

---

## Cross-cutting: observability (add to Phase 0, used by every gate)

Every "Done when" gate measures p99 latency, deliveries per second, drop rates, and connection counts. The `metrics` feature exists but is not wired for these. Before Phase 0's gate can be proven, wire:

- Per-signal-type drop counters (the `record_drop` counters already exist; expose them by signal type).
- A latency histogram for SET-to-ack and publish-to-deliver.
- A connection gauge and an accept-rate counter.

Without these the phase gates are not measurable.

---

## Phases

Each phase is independently shippable and independently testable. Do not start a phase until the previous phase's gate passes. Write the load or bench test first, prove the failure, then fix, then prove the fix. One phase per branch.

### Phase 0: Stop the crash. Make one node survive sustained load.

Prerequisite, delivers value on its own. No new dependencies.

Changes:

- Reproduce first. Write a load test in `clasp-e2e` that opens a few thousand connections, sustains publish traffic for at least 10 minutes, and asserts the process stays responsive and accepts new connections throughout. Add a reconnect-storm dimension (rapid connect/disconnect cycles), since the stress report's "connection resets under load" points at churn, and churn is the real single-box CPU killer, not idle count. Confirm both reproduce on `main`.
- Verify the globstar `/**` bug with a test (correction 3). Fix it if it still reproduces. This must be green before any trie sharding in Phase 1.
- Signal-type-aware drop policy. `try_send_with_drop_tracking_sync` drops uniformly today. Make the policy depend on signal type: Param coalesces to latest value per address; Event treats overflow as backpressure and disconnects a persistently slow consumer rather than silently losing events; Stream, Gesture, and Timeline drop oldest and keep the real-time tail. Wire to the existing drop counters.
- Payload size limit with an explicit error. Make `max_message_size` configurable, raise the default, and return a defined error when exceeded instead of dropping silently (correction 1).
- Accept-side rate limiting and backpressure. Enforce `check_rate_limit` and `messages_per_second` at the connection accept and inbound-read paths so a flooding client is throttled with feedback.
- Graceful shutdown and connection draining. On shutdown, stop accepting, drain in-flight sends, close connections cleanly.
- Wire the observability metrics above.

Files: `crates/clasp-router/src/handlers/mod.rs`, `session.rs`, `router.rs`, `subscription.rs` (globstar), the transports, and new tests under `clasp-e2e/`.

Done when: the 10-minute sustained-load test and the reconnect-storm test pass with no crash, the globstar test passes, oversized payloads return a defined error, a flooding client receives throttling feedback, and the metrics expose per-signal-type drops and p99.

### Phase 1: Single-node capacity. Make one instance handle thousands of connections well.

Pure single-node work, no new infrastructure, no DefraDB. Suggested order within the phase: locks (1A) and write batching (1G) first, then the cheap socket and buffer items (1C, 1F), then the conditional items (1B, 1E) gated on the bench, then the task merge (1D) last.

1A. Shard the two global locks (the throughput unlock).

- Shard the subscription trie: replace the single `RwLock<TrieInner>` (`subscription.rs:308`) with N shards keyed by the first address segment. Matching a concrete address locks only its shard. Keep a small separate set for root-level `*` and `**` subscriptions checked against every shard. Preserve the per-shard partial-wildcard verify-pattern logic, and only after the globstar test from Phase 0 is green.
- Shard the state store: replace `RwLock<StateStore>` (`state.rs:67`) with a `DashMap`-based store keyed by address, matching `signals` and `listeners`. Preserve revision tracking and TTL semantics.

1B. Subscription match cache (conditional). Add a cache mapping a concrete address to its resolved subscriber set, invalidated on subscribe and unsubscribe. Build this only if the Phase 1 bench shows the trie walk is still hot after sharding, on a repeated-hot-address workload. It is a liability under high subscribe/unsubscribe churn. Do not cite EMQX (correction 2).

1C. Right-size per-connection buffers. Each WebSocket connection holds two 1000-slot mpsc channels (`websocket.rs:33`). Make capacity configurable and default it lower (256 is a reasonable start), paired with the Phase 0 drop policy so overflow fails fast. Document the default change (see Backward compatibility).

1D. Reduce tasks per connection (conditional, do last). A connection runs three tasks (router process loop plus transport read and write loops, confirmed). Merge the router processing loop into the transport read path to reach two tasks. This changes backpressure semantics (a slow handler backpressures the socket). Do it only if the bench shows task count is the bottleneck.

1E. Dedicated fanout worker pool (conditional). `broadcast_to_subscribers` spawns a task per broadcast above the threshold. Replace with a small fixed pool consuming a queue, so high-fanout publishing is steady rather than spiky. Gate on the bench showing task churn under sustained high fanout.

1F. Application-level socket tuning. Set `TCP_NODELAY` on accepted connections (not set today, confirmed) so small messages are not delayed by Nagle, and size the `listen()` backlog. The backlog is capped by `somaxconn`; see deployment tuning.

1G. Outbound write batching (the deliveries-per-second lever). The write path sends and flushes per message (`websocket.rs:201`), so throughput is bound by the `write()` syscall rate. In the write-drain task, drain all currently queued frames on each wake: on raw TCP and QUIC use vectored writes over the queued buffers; on WebSocket coalesce drained messages into a single buffered write using `feed()` per frame then one `flush()`. This amortizes the syscall across the queue. Without it, the capacity estimates do not hold.

Files: `subscription.rs`, `state.rs`, `router.rs`, `handlers/mod.rs`, the transports, plus a Criterion bench.

Done when: the bench reports deliveries per second (inbound times fanout) scaling with core count instead of flat-lining on lock contention or syscall rate; a sustained test holds several thousand connections at steady low p99 with bounded memory; all existing router tests pass.

Deployment tuning (required to reach the connection numbers, not router code). Document in `deploy/relay/README.md`, the docs site, and bake into the container and systemd unit. State these as the assumed baseline next to any published capacity number, since the same binary on an untuned host tops out near a thousand connections on file descriptors alone:

- Raise the process file-descriptor limit (`LimitNOFILE` in the systemd unit, `ulimit -n`). The default 1024 caps you near a thousand connections.
- Raise `net.core.somaxconn` to match or exceed the `listen()` backlog from 1F.
- Tune `net.core.rmem_max`, `net.core.wmem_max`, and `net.ipv4.tcp_rmem`/`tcp_wmem`. Per-socket buffers are the dominant memory cost at scale; this trades RAM for connection count. At high connection counts, tune buffers down for small-message fanout.
- Behind NAT or a stateful firewall only, raise `net.netfilter.nf_conntrack_max`. If conntrack is not in the path, this is a non-issue.
- Note: a server accepting inbound on one listen port is not ephemeral-port-limited by connection count. The ~64K limit is per (client-IP, server-port) pair, not per server.

### Phase 2: Durable distributed state. Wire `clasp-state-defra` into the router.

Changes:

- Define a `StateBackend` trait covering get, set, snapshot, revision, and TTL. Provide `InMemoryStateBackend` (the sharded store from Phase 1, default, zero deps) and `DefraStateBackend` (wraps `clasp-state-defra`).
- Bound the DEFRA write queue. Replace the `unbounded_channel` at `store.rs:99` and `:708` with a bounded channel plus a coalescing policy for Param writes (only the latest value per address matters, so collapse pending writes per address under pressure).
- Gate `DefraStateBackend` behind a `defra-state` Cargo feature so the default build links nothing. Keep the trait gated so the WASM target never pulls tokio-net or async network code.

Files: `state.rs`, `clasp-state-defra/src/store.rs`, router wiring in `router.rs` and `lib.rs`.

Done when: a single node with the feature restarts and reloads its Param state, the two-node CRDT convergence integration test in `clasp-state-defra` still passes, and the default build is unchanged with no new linked dependencies.

Built: `StateBackend` trait with an in-memory default and `DefraStateBackend` behind the `defra-state` feature (`Router::with_defra_state`), a bounded coalescing write-back queue, and preload on start. The poll-sync was initially inert because `start_sync` cloned the cache by value; Phase 3 fixed it by sharing the cache as `Arc<DashMap>`, and the merge is revision-aware and atomic per entry. The write-back upsert now skips a write whose (revision, origin) is below the stored row; the read and the update are two requests, so the race is narrowed, not closed.

### Phase 3: Real-time horizontal fanout. The signal bus.

The half DefraDB cannot do. Cross-pod Event, Stream, Gesture, Timeline delivery, and immediate Param-change propagation that does not wait for the 5s CRDT poll.

Changes:

- Define a `SignalBus` trait: `route_publish`, `route_event`, a per-session connect that returns a receiver, disconnect, and `is_local`. Provide `LocalSignalBus` (default, zero deps) and `NatsSignalBus`.
- Address-to-subject mapping. Map CLASP `*` (one segment) to NATS `*` (one token) and a trailing CLASP `**` to NATS `>` (one-or-more trailing tokens, valid only at the end). Confirm CLASP's wildcard grammar first: NATS `>` is only valid at the end, so if CLASP allows `**` mid-pattern (for example `/a/**/b`) there is no direct NATS equivalent and that case needs a wider subscription plus local trie filtering. NATS tokens are dot-delimited with a restricted charset, so encode CLASP segments containing dots, spaces, or literal wildcard characters rather than substituting naively.
- On cross-pod publish, send to NATS. Each pod subscribes to the subjects covering its local subscriptions and fans out received signals to local sessions via the existing per-connection send path. The bus does cross-node matching; the pod runs its local trie only against its own connections. Keep this subject-interest model for high-fanout broadcast rather than FreshBlu's central-router model, which does a per-subscriber presence lookup and does not scale to CLASP's fanout (see the FreshBlu appendix). The `MessageBus` trait in `freshblu-server/src/bus.rs` and the local hub in `hub.rs` are the templates for this trait and the local fanout. Use rmp-serde over the bus, not JSON.
- For immediate Param propagation, publish a Param-change notification on the bus in addition to the DEFRA write, and carry the revision number so receivers discard stale-versus-cache. DefraDB remains source of truth and resolves conflicts; the bus makes propagation feel instant. This is a dual-write with two latencies, so read-after-write across pods can briefly see the bus value before convergence; the revision number is what keeps that safe.
- Handle bus-side slow consumers: NATS core drops slow consumers, so a pod that cannot keep up must surface that rather than silently lose signals.
- Gate `NatsSignalBus` behind a `nats` Cargo feature. Secure the pod-to-bus and inter-pod channel (auth on the backbone), even though capability tokens are Phase 5.

Files: new `crates/clasp-bus` (trait plus both implementations), router integration in `router.rs` and the handlers, address-to-subject mapping co-located with the address logic.

Done when: two pods on one NATS server deliver an Event from a client on pod A to a subscriber on pod B within single-digit milliseconds, wildcard subscriptions match across pods, and the default build with `LocalSignalBus` behaves exactly as before.

Built: `crates/clasp-bus` with the subject mapping, `SignalBus`, `LocalSignalBus` and `NatsSignalBus` (connect options for auth and TLS, slow-consumer counting), refcounted per-registration bus interest in the router, and cross-pod Events, Param SETs, bundles and gestures. Added beyond the plan: duplicate suppression (`SignalDeduper`), because NATS delivers a message once per matching subscription and overlapping subscriptions on one pod double-delivered; and a hybrid revision clock with an origin tiebreak (cluster mode only), because per-pod revision counters diverged permanently on equal revisions and ignored a writer that moved to a pod with no history. Verified against real NATS 2.11.

### Phase 4: Cross-pod session routing and presence.

Changes:

- Define a `PresenceStore` trait: register, heartbeat, unregister, find-node. Provide a no-op default, `RedisPresence` (recommended, the mature path), and optionally `NatsKvPresence` (JetStream KV, requires NATS >= 2.11 for per-key TTL, see appendix). TTL ~30s with a 15s heartbeat so a crashed pod's sessions auto-expire. FreshBlu's `presence.rs` is near-portable for the Redis path (`SETEX` register, `EXPIRE` heartbeat, background heartbeat task, `get_pod` lookup). Never enumerate with Redis `KEYS`; use `SCAN`.
- Route direct session-targeted messages through presence: look up the target's pod, forward over the bus to a per-pod delivery mailbox subject, deliver locally. This is FreshBlu's `delivery.{pod_id}` plus `DeliveryEnvelope` pattern; adopt it as is.
- For GET, default to reading the local converged cache (eventually consistent). Offer a presence-routed strong-read option for read-your-writes across pods. Warm a cold pod's cache from DefraDB before serving authoritative reads (see Load balancer reality).
- Confirm any pod accepts any connection and that reconnection to a different pod cleanly takes over the prior session entry.

Files: new `crates/clasp-presence`, router integration, GET handler `crates/clasp-router/src/handlers/get.rs`.

Done when: a client disconnected from pod A and reconnected to pod B resumes correctly, a direct message to a session on another pod is delivered, and killing a pod expires its presence entries within the TTL.

Built: `crates/clasp-presence` (`PresenceStore` with fenced register, batched heartbeat that re-creates lost entries, fenced unregister; `NoopPresence`, `InMemoryPresence`, `RedisPresence` behind `redis` using Lua), a per-pod mailbox subject `clasp-direct.{pod}` outside the address space, cross-pod P2P signals and announces, and relay wiring (`--pod-id`, `--nats-*`, `--redis-url`, `--presence-ttl`, `--presence-heartbeat`, `--state-backend`, and a real `router.stop()` on shutdown). Gates verified with two relay processes on real NATS and Redis (`deploy/relay/tests/cluster_presence_test.rs`). Deliberate changes from the plan:

- No session resume. The protocol has no resume identity (a session id is a fresh UUID per HELLO), so "reconnected to pod B resumes correctly" was reduced to: the reconnect works on B and its writes are accepted everywhere. Presence is still fenced so a stale pod cannot erase a newer owner. A resume token would be a wire change and needs a decision.
- No presence-routed strong read. Params have no owning pod, so there is nothing to route a GET to. A DefraDB read-through is the right mechanism once the write-back is fully revision-conditioned.
- Direct delivery is at most once and never re-forwarded; a miss at the receiving pod is counted.

Left for Phase 5 or follow-ups: delivery-time read-scope recheck, bus authentication enforcement and NATS subject permissions, cross-pod late-joiner state for the in-memory backend, rule-engine and MQTT/OSC adapter traffic across pods, cross-pod locks, a cap on distinct bus subjects per pod, GET on a miss sending no reply, and a Docker image that can include the cluster crates.

### Phase 5: Delivery guarantees and authorization. Reliability on top of scale.

Changes:

- At-least-once delivery for Events via NATS JetStream durable consumers, scoped to subscriptions that opt into the higher QoS. Streams, Gestures, and Timelines stay best-effort.
- Persistent session replay on reconnect for clients that request it, backed by JetStream.
- Address-pattern capability tokens with signal-type granularity. `clasp-caps` exists; extend it to scope tokens by address pattern and signal type, and enforce in the handlers and on the bus and presence paths. Recheck capability at delivery time, not only at subscribe time, so a revoked subscriber stops receiving (FreshBlu's audit found broadcast skips this recheck). Enforce in the shared handler layer so WS, TCP, QUIC, and MQTT cannot diverge (FreshBlu's WS path bypassed checks the HTTP path enforced).

Files: `crates/clasp-caps`, the handlers, bus and presence integration.

Done when: an Event published while a subscriber is briefly disconnected is delivered on reconnect, and a capability token scoped to `/lights/**` for Param-write only is enforced against an attempt to emit an Event there.

Built: both gates pass. Event replay follows `.internal/QOS-REPLAY-DESIGN.md` and differs from the plan above: no per-subscriber durable consumers (there is no resume identity, and durables would leak), but client-held cursors over one event log. `--replay-pattern` chooses the logged addresses; a single relay keeps the log in memory, a cluster in the JetStream stream `CLASP_EVENTS`, which every pod reads in the same order. Resumable subscriptions are in the Rust, JS and Python clients (wire: SUBSCRIBE `resume`, LOGGED 0x25, WELCOME `resume`, ERROR 410). Capability tokens are hardened (a delegation is bound to its parent's key, write rules see the token's subject) and scopes can be limited by signal type. Also built in this phase: token expiry and revocation recheck (`--token-recheck`), MQTT held to token scopes, a NATS permissions config, and signed tokens for cluster-wide login. Not built: the delivery-time scope recheck, which only matters if scopes ever change within a session; today a scope change closes the session at the next recheck.

---

## Ground rules

- Commit authorship: never add Claude as author, co-author, or contributor. No `Co-Authored-By` trailers. From the repo `CLAUDE.md`.
- Prose and code style: no emojis, no em-dashes or double dashes, no AI filler vocabulary. Plain comments and commit messages.
- Keep the default build dependency-free. NATS, DefraDB, and Redis are Cargo features. Keep the trait abstractions gated so the WASM target never pulls tokio-net or async network code.
- Test-first per phase. Prove the failure or the ceiling, then fix, then prove the fix. Do not advance until the gate passes.
- Do not rebuild what exists. Reuse the bounded transport mailboxes, the drop counters, the off-hot-path fanout, `clasp-state-defra`, `clasp-journal-defra`, and the federation crate behind the traits described here.
- Keep federation orthogonal. A cluster is the unit of scale; federation links clusters.

## Suggested order of branches

1. `phase-0-stability`
2. `phase-1-single-node-capacity`
3. `phase-2-defra-state`
4. `phase-3-signal-bus`
5. `phase-4-presence-routing`
6. `phase-5-qos-caps`

A deployment can stop after Phase 1 for a genuinely more scalable single instance, after Phase 2 for added durability, or go on to the symmetric cluster in Phases 3 and 4 with Phase 5 hardening it.

## Documentation to update per phase

- Phase 0: stress-test report follow-up, payload-limit and rate-limit behavior in `docs/server/` and the docs site.
- Phase 1: deployment tuning baseline in `deploy/relay/README.md`, `docs/deployment/`, the docs site, the container, and the systemd unit. Capacity numbers stated next to their tuning assumptions in `README.md`.
- Phases 2 to 5: feature-flag reference and a new state/signal/presence architecture page on the docs site (`apps/docs/`) and in `docs/concepts/architecture.md`. Update `DEFRA.md` for the wired state backend.

---

## Appendix: research notes grounding the cluster choices

- EMQX reaches its connection numbers on the Erlang/BEAM process-per-connection model plus the Mria/RLOG split (stateful core nodes hold the routing table, stateless replicant nodes terminate connections, cross-node delivery is interest-based over a dedicated channel). The single biggest 5.0 win was moving the topic trie from a replicated Mnesia table to local ETS, making subscription handling asynchronous. There is no per-message match cache; matching is an indexed trie plus a separately replicated routing table. The stateless-replicant-plus-shared-routing-table shape is the closest reference architecture for this plan.
- NATS core is fire-and-forget, at-most-once, in-memory, interest-only delivery, the right tool for ephemeral fanout. JetStream adds persistence, at-least-once, and the KV and Object stores. Subject wildcards: `*` matches exactly one token anywhere, `>` matches one or more trailing tokens and is valid only at the end. Cluster interest spreads over a full-mesh one-hop route protocol, not gossip (gossip is only for topology discovery).
- NATS JetStream KV per-key TTL requires NATS >= 2.11; before that, TTL was bucket-level only. There is an open bug (nats-server #6959) where updating a value can reset the per-key TTL. If using the KV presence path, pin NATS >= 2.11 and test heartbeat-renew explicitly. Redis `SET NX EX` is the more mature option for `session_id -> node_id` with TTL; the trait-with-two-implementations approach keeps the choice open.
- Single-box WebSocket ceiling: low thousands to low tens of thousands of well-behaved connections on a tuned box is realistic, gated by file descriptors, socket buffers, and `somaxconn`. Per-connection memory is dominated by socket send and receive buffers (roughly 2 to 10 KB idle, higher when queued), not the tokio runtime. Connection churn (TLS handshake storms) is the real CPU killer, not idle count, which is why the Phase 0 test includes a reconnect-storm dimension. `TCP_NODELAY` plus application-level batching is the correct default for small-message real-time traffic.
- The general horizontal-scaling pattern (stateless WS nodes, a shared pub/sub bus, a TTL presence store) is settled across Socket.IO with the Redis adapter, Soketi, Centrifugo, and Phoenix Channels. This plan fits that pattern, with the bus being either NATS or a future router-to-router protocol, and presence being NATS KV or Redis.

---

## Appendix: FreshBlu as a reference implementation

FreshBlu (https://github.com/virgilvox/freshblu, same author) is a Rust reimplementation of Meshblu/Octoblu that already ships this exact architecture: a single binary with zero dependencies by default (SQLite plus an in-memory bus), scaling horizontally to NATS plus PostgreSQL plus Redis, with every shared concern behind a trait. It is the closest working precedent for this plan and several of its choices validate ours. It is device-to-device M2M messaging, not hierarchical-topic pub/sub, so the fanout topology differs (see below).

Direct mappings, with FreshBlu source as a template to port from:

- `MessageBus` trait (`freshblu-server/src/bus.rs`), with `LocalBus` and `NatsBus`, is the template for the Phase 3 `SignalBus` trait. Method set: `publish`, `publish_many`, `connect -> broadcast::Receiver`, `disconnect`, `is_online`, `online_count`.
- `MessageHub` (`hub.rs`) is the local fanout layer: `DashMap<Uuid, broadcast::Sender>`, default channel capacity 256. This validates the Phase 1C choice of 256 as the per-connection buffer default.
- `PresenceTracker` (`presence.rs`) is the Phase 4 `PresenceStore`, near-portable: Redis `SETEX` with a 30s TTL, `EXPIRE` heartbeat every 15s, background heartbeat task aborted on disconnect, `get_pod` lookup. The plan's TTL and heartbeat numbers are this code's numbers. FreshBlu chose Redis over NATS KV for presence, consistent with this plan's note that Redis is the more mature presence path. Note: `PresenceTracker` is "defined but not yet wired into startup," the same built-but-unwired status as `clasp-state-defra`. Wiring is the work.
- `DeviceStore` trait plus a `CachedStore` decorator (SQLite and PostgreSQL backends, cache TTLs auth 5min / device 60s / subscribers 60s) is the template for the Phase 2 `StateBackend` trait, with DefraDB in place of PostgreSQL.
- `RateLimiter` (`rate_limit.rs`) is a sliding-window-per-identity limiter (DashMap, background eviction every 5 min), a template for Phase 0 accept-side rate limiting.

The divergence that matters: cross-pod fanout topology. FreshBlu uses a central-router topology. Gateways publish to identity-keyed subjects (`freshblu.device.{uuid}.inbox`, `freshblu.broadcast.{uuid}`). A separate `freshblu-router` process subscribes with `>` to catch all events, resolves subscribers against the store (`get_subscribers`), looks up each subscriber's pod in Redis (`get_pod`), and republishes a `DeliveryEnvelope` to that pod's mailbox (`freshblu.delivery.{pod_id}`). NATS does no topic matching; it is dumb transport and the store-backed router is the brain. This works for FreshBlu because Meshblu is identity-routed with small per-message fanout, so a per-subscriber Redis lookup loop is acceptable.

CLASP must not copy this for Phase 3 broadcast. CLASP is hierarchical-topic pub/sub with potentially large fanout, and a per-subscriber `get_pod` loop is O(subscribers) Redis round-trips per published message. Split by fanout shape instead:

- Topic and wildcard broadcast (high fanout): keep Phase 3 as the NATS subject-interest model. One publish, NATS delivers to the pods with interest, each pod fans out locally. This is the EMQX cluster model. Keep FreshBlu's central-router only as a fallback for pathological wildcard patterns that cannot map to a NATS subject (mid-pattern `**`).
- Direct session-to-session (Phase 4): adopt FreshBlu's pattern as is. Redis presence plus a per-pod `delivery.{pod_id}` mailbox plus a `DeliveryEnvelope` is exactly Phase 4.

Warnings from FreshBlu's own audit, applicable to CLASP:

- Recheck capability at delivery time, not just at subscribe time. FreshBlu broadcast skips the subscriber permission recheck, so a revoked subscriber still receives. This affects Phase 5.
- Enforce capabilities in the shared handler layer, not per-transport. FreshBlu's WS handlers bypass checks the HTTP handlers enforce. CLASP's WS, TCP, QUIC, and MQTT paths must not diverge.
- Never use Redis `KEYS` (O(N), blocks the server); use `SCAN`. Applies to any `RedisPresence` enumeration.
- Watch for `block_on` inside `spawn_blocking` (FreshBlu's MQTT auth has this deadlock risk). CLASP has an `mqtt-server` feature.
- Use rmp-serde (msgpack) over the bus, not JSON (FreshBlu uses JSON). Consistent with the CLASP codec and smaller on the wire.

Deployment ergonomics: FreshBlu ships one binary with all backends compiled in and selects at runtime via env vars (`NATS_URL`, `DATABASE_URL`, `REDIS_URL`); prod compose is NATS plus PostgreSQL plus Redis plus 2x gateway plus 2x router. This plan keeps the backends Cargo-feature-gated to preserve the truly dependency-free default and the WASM target, which is the stricter and correct choice for CLASP. It can have both: feature-gate for default and WASM, and also ship the existing `full`-feature relay binary that runtime-selects backends via env, matching FreshBlu's one-artifact ops.
