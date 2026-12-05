# Event Replay and At-Least-Once Delivery: Design

Built: wire (5da61bf), single-node router (87c45ba), Rust client (28f04d6), JetStream backend (3d5e9e1), relay flags (0e54f7c), JS SDK (5cf48b6), Python binding (88fde49, 98cec79), docs (62b5543). Status: done; approved 2026-12-04 (all four open questions answered with the recommended option: wire changes including the JS SDK, client-held cursors, server-configured patterns, in-memory ring on a single node). Phase 5 item (b) of `.internal/SCALING-PLAN.md`.

Gate from the plan: an Event published while a subscriber is briefly disconnected is delivered on reconnect.

## What exists today

- `--journal` makes a router log local SETs and PUBLISHes (sqlite, memory or DefraDB). Each entry gets a sequence number, but the append runs in a spawned task after fanout, so the sequence is not known when the signal is delivered.
- `REPLAY {pattern, from, to, limit, types}` returns journal entries by wall-clock time. A client has no cursor to resume from: deliveries carry neither the journal sequence nor the journal timestamp, so it can only guess with its own clock and get gaps or duplicates.
- In a cluster each pod journals only its own writes (remote applies are deliberately not journaled), so a client that reconnects to another pod cannot replay what was published on the first one.
- A session that drops 1000 events under backpressure is disconnected (`EVENT_DROP_DISCONNECT_THRESHOLD`). Below that, drops are silent.
- Wire facts that constrain the design:
  - The binary PUBLISH flags byte has no free bit, and an old decoder reads any 4 trailing bytes as `rate`. A sequence number cannot be added to PUBLISH without breaking old clients.
  - SUBSCRIBE options use a flag byte with 4 of 8 bits in use, so a new option fits.
  - HELLO and WELCOME already carry a `features: Vec<String>` list for negotiation.
  - Message codes 0x25 to 0x2F are free.
- async-nats 0.38 ships JetStream without an extra feature, including ordered push consumers and `DeliverPolicy::ByStartSequence`.

## Proposal: client-held cursors over an event log

The plan says "JetStream durable consumers". This proposal keeps JetStream but drops per-subscriber durable consumers in favour of a cursor the client holds. The reasons:

- A durable consumer needs a durable subscriber identity. The protocol has none (a session id is new on every HELLO), and adding a resume identity was deferred in Phase 4 as a wire change.
- Durable consumers are server state per subscriber. Clients that never return leak consumers until an inactivity threshold removes them, and each consumer costs the NATS server memory.
- With a cursor, the pod a client reconnects to needs no knowledge of the previous connection. It reads the log from the cursor, checks the new token's read scope, and goes live. That works the same on one node and across pods.

### The model

1. **Logged patterns are server configuration.** `--replay-pattern /chat/**` (repeatable) names the addresses whose events go into the log, with a retention: `--replay-max-age 10m`, `--replay-max-bytes 256MB`. Clients cannot make the server persist arbitrary traffic. Only Events are logged; Streams, Gestures and Timelines stay best-effort as the plan says, and Params already have late-joiner state.
2. **Every logged event gets a log sequence before it is delivered.** The sequence is cluster-wide on JetStream (the stream sequence) and per router on a single node.
3. **A subscription opts in with `SubscribeOptions.resume`.** `resume: Some(n)` means "first replay the retained events after n that I may read, then go live"; `Some(0)` replays everything retained; `Some(u64::MAX)` starts from the present. A subscription without the option is delivered exactly as today. After the replay the router sends `ACK {address: pattern, revision: log position, correlation_id: subscription id}`, so a client has a cursor even when nothing matched (otherwise a subscriber that saw no events before a disconnect could not resume without either missing or re-receiving everything).
4. **Deliveries to an opted-in subscription carry the sequence.** They use a new message type, `LOGGED` (0x25): a sequence number followed by an encoded PUBLISH. Only subscriptions that asked for cursors get it, so old clients never see the new type.
5. **The client keeps the highest sequence per subscription and sends it on resubscribe.** clasp-client's `resubscribe_all` already runs after a reconnect; it adds `resume: last_seq`. The client drops any delivery at or below the cursor, so the application sees each logged event once. The cursor is exposed (`Subscription::cursor()`), so an app that restarts can persist it.
6. **A cursor older than retention is reported, not hidden.** The server sends `ERROR 410 "replay cursor expired"` with the address, then replays what it still has. The application learns that it missed events.
7. **A logged subscription is never silently thinned.** If an opted-in subscription would drop a logged event under backpressure, the session is closed at once (instead of after 1000 drops), and the client resumes from its cursor on reconnect. Silent loss becomes delay.

What a client gets: at-least-once delivery of logged events across disconnects and pod changes, within the retention window, with duplicates removed by the client, and a 410 when the window was exceeded. Ordering is the log's order, which on JetStream is the same on every pod.

### Single node: in-memory ring

`EventLog` trait in clasp-router (or a small new module):

```rust
trait EventLog: Send + Sync {
    /// Append a logged event and return its sequence. Called before fanout.
    fn append(&self, address: &str, frame: Bytes) -> u64;
    /// Events after `seq` whose address matches `pattern`, oldest first, and
    /// whether `seq` is older than what the log still holds.
    fn read_after(&self, pattern: &str, seq: u64, limit: usize) -> (Vec<(u64, Bytes)>, bool);
    fn last_seq(&self) -> u64;
}
```

The single-node backend is a bounded ring (count, bytes and age limits) with a synchronous append, so the sequence is known before fanout and costs no I/O. It does not survive a restart; that is acceptable for "briefly disconnected". The existing journal is unchanged and keeps serving REPLAY for long-term history.

### Cluster: JetStream

- One stream, `CLASP_EVENTS` (name configurable), subjects `clasp-log.>`, using the same address encoding as the bus. Retention by limits: `max_age` and `max_bytes` from the flags, file storage, replicas configurable. The relay creates or updates it at startup.
- A logged event is published to JetStream instead of the core bus subject, with `Nats-Msg-Id = {pod}:{local counter}` so a retried publish is not stored twice. The publish waits for the JetStream ack before the PUBLISH is acknowledged to the sender (QoS Confirm becomes meaningful for logged addresses).
- Each pod runs one ordered push consumer on `clasp-log.>` (DeliverPolicy::New at start), and delivers what it receives to local subscribers with the stream sequence. Every pod sees logged events in the same order with the same sequences. The pod's own events come back through the consumer too, so local and remote subscribers get one path and one order.
- Resume on SUBSCRIBE with `resume: n`: the pod notes the sequence its live consumer has reached (L), reads `n+1 ..= L` from the stream with a short-lived ordered consumer filtered to the pattern's subject (the same wide subject the bus uses when NATS cannot express a pattern exactly, then filtered by the router's matcher), and holds live deliveries for that subscription in a buffer until the read finishes. Buffered deliveries at or below L are dropped, the rest flushed. The client's own dedupe covers any overlap.
- Per-pod mailboxes, P2P signals and Params are unchanged and stay on the core bus.
- As built (step 4): `clasp_bus::JetStreamLog` (stream setup, `append` with `Nats-Msg-Id` and a `Clasp-Author` header, `live(after)` on an ordered pull consumer, `read(after, through, subjects)` on an ephemeral pull consumer that stops at `through` or when nothing is pending) and `EventLog::shared(patterns, log)` in the router. The pod consumer is opened at serve time from the stream's last sequence, and reopened after the last delivered sequence if it fails; an event at or below that sequence is skipped. If an append fails the publisher gets ERROR 503 and nobody gets the event. Every pod reads every logged event, whatever its local interest. A failed catch-up read closes the session with 503 so the client resumes.
- NATS permissions: the shipped `nats-cluster.conf` gains `clasp-log.>` and the JetStream API subjects (`$JS.API.>` scoped to the stream) for the relay user.

Cost: a logged event takes a JetStream round trip (publish, store, ack, consumer delivery) before it reaches any subscriber, including subscribers on the same pod. Expect low single-digit milliseconds on a local NATS with file storage. Patterns that are not logged keep today's path and latency.

### Security

- Resume replays only what the new connection's token may read: the strict read scope is checked on SUBSCRIBE as today, and every replayed event is matched against the subscription pattern. A revoked token cannot resume.
- The log holds payloads for the retention window. That is new data at rest on the NATS server; the docs must say so, and encrypted (E2E) payloads stay opaque.
- Write rules ran when the event was first published; replay does not re-run them.

## Wire changes (need sign-off)

All additive. An old client never sends `resume`, so it never receives `LOGGED`. A new client against an old server: the old server ignores the unknown SUBSCRIBE flag bit and its trailing bytes (checked: the 4.5 Rust `decode_subscribe` reads only the bits it knows and never checks for leftover bytes; the JS relay decoder still needs the same check), so the client gets plain PUBLISH deliveries with no cursor, and `WELCOME.features` without `"resume"` tells it so.

1. `SubscribeOptions.resume: Option<u64>`: next free flag bit, u64 after the existing options.
2. `LOGGED` message, code 0x25: `[u64 seq][PUBLISH body]`.
3. `WELCOME.features` includes `"resume"` when the router has an event log. The binary WELCOME carries features as a bitmask and dropped unknown names, so `resume` is bit 0x02 (an old decoder ignores it).
4. The ACK after a resumable SUBSCRIBE (existing message, new use) carries the log position in `revision`.
5. ERROR code 410 for an expired cursor.

Implementations to update: clasp-core (Rust codec and types), clasp-client (cursor tracking, resubscribe), the JS core codec and client, the Python binding if it decodes frames itself, and the protocol docs.

## Alternatives considered

- **Per-subscriber JetStream durable consumers with client ACKs** (the plan's wording). Needs a resume identity and per-subscriber server state; heavier, and leaks consumers. Rejected for now; the cursor design can add durables later for clients that cannot hold a cursor.
- **Stamp the cursor in PUBLISH.timestamp or the frame timestamp.** No wire change, but it overloads a field with other meaning (gesture timing, sender time) and timestamps are not unique. Rejected.
- **Use the existing journal as the log.** It appends after fanout in a spawned task, and on a cluster each pod's journal holds only its own writes. Making it synchronous puts disk I/O on the hot path. Rejected for live cursors; the journal stays for history.
- **Publisher-chosen persistence (QoS Confirm on PUBLISH means "log this").** Lets any writer fill the log. Rejected in favour of server-configured patterns.

## Build order (test-first, each step committed)

1. Wire: `resume` option, `LOGGED`, features flag, codec round-trip and old-decoder compatibility tests (decode a new SUBSCRIBE with the 4.5 decoder logic).
2. Router: `EventLog` trait, in-memory ring, `--replay-pattern` config on `RouterConfig`, LOGGED delivery to opted-in subscriptions, resume read with buffered handoff, 410, drop-to-disconnect for logged subscriptions. Gate test in process: subscriber disconnects, events are published, subscriber reconnects with its cursor, receives exactly the missed events in order.
3. Client: cursor per subscription, resume on resubscribe, dedupe, `cursor()`.
4. JetStream backend (clasp-bus `nats` feature, or a `jetstream` feature): stream setup, publish with msg id, pod consumer, resume reader. Gate on real NATS 2.11 in Docker with two relays: subscriber on pod A disconnects, events are published on pod B, subscriber reconnects to pod B or C and gets them.
5. Relay flags, `nats-cluster.conf` permissions, docs (protocol reference, cluster.md, relay-cli.md, a QoS page), JS client.

## Open questions for the user

1. Approve the wire changes above, including the JS SDK update in the same release.
2. Client-held cursors instead of server-side durable consumers.
3. Server-configured logged patterns rather than publisher QoS.
4. Single-node ring only (lost on restart), or should the single-node log also be durable (sqlite)?
