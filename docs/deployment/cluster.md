---
title: Running a Cluster
description: Run several relays as one cluster over NATS, with optional Redis presence and DefraDB state
order: 9
---

# Running a Cluster

A cluster is several identical relay processes (pods) behind a load balancer that act as one relay. A client connects to any pod. A signal published on one pod reaches matching subscribers on every pod. Adding pods adds capacity.

A cluster is not federation. Federation links separate sites, each with its own namespace and its own authority. A cluster is one logical relay spread over several processes, usually in one network. You can federate clusters.

## What you need

| Component | Required | Role |
|---|---|---|
| NATS | yes | The signal bus between pods. JetStream only with `--replay-pattern` ([Event replay](#event-replay)) or `--state-backend kv` (NATS 2.11+, [Parameters in NATS](#parameters-in-nats)) |
| Redis 6.2+ or Valkey | no | Session presence: a sender learns at once (404) that a session on a crashed pod is gone |
| DefraDB | no | One durable parameter store shared by all pods |

Build the relay with the backends you use. `full` includes all of them; each stays dormant until selected at runtime. The relay needs Rust 1.89 or later.

| Cargo feature | Enables |
|---|---|
| `nats` | `--nats-url` and the `--nats-*` auth flags |
| `presence-redis` | `--redis-url`, `--presence-ttl`, `--presence-heartbeat` (includes `nats`) |
| `defra-state` | `--state-backend defra` |
| `nats` | also `--state-backend kv` and `--kv-replicas` |

```bash
cargo build --release --features full

# Every pod runs the same command
NATS_URL=nats://nats.internal:4222 NATS_USER=relay NATS_PASSWORD=... \
REDIS_URL=redis://redis.internal:6379 \
clasp-relay --pod-id "$HOSTNAME" --health-port 8080 --health-host 0.0.0.0
```

See the [Relay CLI reference](../reference/relay-cli.md) for every flag.

## Securing NATS

Every pod trusts what arrives on NATS, so NATS is the cluster's security boundary. The repository ships a server config for it, `deploy/relay/config/nats-cluster.conf`:

- Relay pods log in as the `relay` user of a dedicated `CLASP` account. Other users of the same server cannot see CLASP traffic.
- That user may publish and subscribe only on `clasp.>` (signals), `clasp-direct.>` (per-pod mailboxes) and `clasp-state.>` (parameter values for [late joiners](#late-joiners)), plus what the event log needs (publishing on `clasp-log.>` and the JetStream API subjects of the `CLASP_EVENTS` stream) and what `--state-backend kv` needs (`$KV.>` and the JetStream API calls to create, read and scan the `clasp-params-00` to `-15` buckets), and replies on `_INBOX.>`. A relay may create and update only those seventeen streams, and cannot delete or purge any. The relay needs nothing else; drop the kv or event-log lines if no relay uses them.
- Connections without credentials are refused.
- `max_payload` is set to 17 MB. A CLASP frame carries at most 65535 payload bytes, so the NATS default of 1 MB already fits any signal; keep `max_payload` at 1 MB or more. A signal larger than `max_payload` would be delivered on the pod that received it but not to other pods, and the pod would log `Signal bus publish ... failed`.

```bash
CLASP_NATS_PASSWORD=... nats-server -c deploy/relay/config/nats-cluster.conf
NATS_USER=relay NATS_PASSWORD=... clasp-relay --nats-url nats://nats.internal:4222 ...
```

For production, replace the plaintext password with a bcrypt hash (`nats server passwd`) or switch to NKeys or a creds file (`--nats-creds`), and enable the TLS block in the config together with `--nats-require-tls`.

## Pod ids

Each process start has its own pod id. Pods use it to ignore their own messages on the bus, to suppress duplicates, to break ties between parameter writes, and to own sessions in the presence store. Two live processes, or two incarnations of one pod, must never share one. The relay makes sure of this by appending a random suffix: `--pod-id relay-0` runs as `relay-0-3fa9c1d2`. Passing the Kubernetes pod name or `$HOSTNAME` is safe and makes logs readable. The id in use is printed at startup.

## What crosses pods

Each pod subscribes on NATS to the subjects that cover its own clients' subscriptions, and only those. A published signal goes to NATS once; NATS hands it to the pods that have interest; each pod then matches it against its own subscription trie and delivers locally. Wildcard subscriptions that NATS cannot express exactly (a `**` in the middle of a pattern) subscribe to a wider subject, and the local trie filters out the extra traffic. When two subscriptions on one pod overlap, NATS delivers the signal once per subscription and the pod drops the duplicates.

These cross pods:

- PUBLISH: events, streams, gestures and timelines, including inside bundles.
- Parameter SETs, including inside bundles.
- Parameter values a pod fetches from the others when it starts to need a subject (see [Late joiners](#late-joiners)).
- P2P announces.
- P2P signals to a session on another pod (see [Presence and direct messages](#presence-and-direct-messages)).
- Writes through the MQTT and OSC adapters (`--mqtt-port`, `--osc-port`), as parameter SETs. MQTT subscriptions and OSC peers take bus interest like any client, so they also receive writes made on other pods.
- SETs and PUBLISHes of rules that a SET or PUBLISH triggered (`on_change`, `on_threshold`, `on_event`). Only the pod that took the write runs those rules, so each action happens once in the cluster.

These do not:

- Actions of `on_interval` rules. Every pod runs its own timer and applies them locally, so each subscriber gets them from its own pod, once per interval. Sending them across would repeat each one once per pod.

Rule conditions, thresholds and `set_from_trigger` read the state of the pod that runs the rule, which with `--state-backend memory` holds only the addresses its clients subscribe to (see [Late joiners](#late-joiners)).

## Parameters and revisions

A SET that arrives from another pod is applied to local state only if it is newer, then delivered to local subscribers. In a cluster, "newer" is decided by a hybrid revision clock:

- A pod mints a revision as the larger of the previous revision plus one and the current wall clock in microseconds. A pod with no history of an address therefore writes above any earlier write anywhere, as long as clocks are roughly in sync.
- When two writes carry the same revision, the one from the higher pod id wins on every pod.

So all pods that receive a set of writes settle on the same value, and a client that reconnects to another pod and writes again is not ignored. A single relay without a bus keeps the plain revision counter (1, 2, 3).

What this does not give you:

- With `--state-backend memory`, a GET is answered from the pod's own state, so a GET for an address no client on that pod subscribes to can miss a value written on another pod (see [Late joiners](#late-joiners)). Use `--state-backend kv` ([Parameters in NATS](#parameters-in-nats)) or `defra` so every pod reads one durable store.
- If clocks drift apart by more than the gap between two writes to the same address, the pod with the faster clock wins.
- Locks and expected revisions are checked on the pod the writer is on. A lock keeps out only that pod's writers, and a newer write from another pod replaces a value locked locally. For addresses that need them to hold across pods, use [strict params](#strict-params).

### Late joiners

The bus carries a SET only to the pods that have interest in it when it is written. With the default `--state-backend memory`, a pod therefore holds a parameter only if one of its clients was subscribed to it at the time.

To fill the gap, a pod that starts to need a NATS subject (the first subscription on that pod that maps to it) asks every other pod for the parameter values under the subject. Each pod answers with the values under it that it minted (written by its own clients), plus those minted by pods it takes as gone, and the asking pod applies them by the rule for a live SET from another pod: only if newer. So with many pods holding a subject, a request still gets each value about once.

Every pod publishes a beat on `clasp-state.alive` every 3 s, and a last one when it shuts down. A pod not heard from for 10 s is taken as gone, and its values are then answered by every pod that holds them. A request sent while a crashed pod was not yet taken as gone misses that pod's values, so when a pod is taken as gone, each pod asks again for the subjects it requested since that pod's last beat: a subscriber there gets those values up to about 10 s late. The subscribing client gets the pod's own snapshot at once and the fetched values as SETs right after, a few milliseconds later on a local network. A value the pod already held is not sent to its subscribers again.

Requests for one subject go out at most once a second. A pod that subscribes again inside that second asks once more when the second ends, so a value written while it had no interest still arrives. `--no-bus-state-sync` turns the fetch off. With `--state-backend defra` it is off, since every pod reads the same store.

In a cluster a new session gets an empty SNAPSHOT after WELCOME (`--welcome-snapshot empty`, the default with `--nats-url`), not every parameter the pod holds: that held only what the pod had seen, and building it for every client of a reconnect storm costs time in proportion to the state. Clients get parameters through their subscriptions, each answered with its own snapshot, and 5.0 clients send a GET to the router for an address no subscription covers. Pass `--welcome-snapshot full` to send the pod's parameters as a single relay does.

What it does not cover:

- A GET without a subscription triggers no fetch (see above).
- Values restored with `--persist` carry no cluster revision and are not sent until they are written again.
- A fetched value's TTL starts again on the pod that fetched it.
- A pod that is down or unreachable when the request goes out contributes nothing. A value only it held arrives with the next write.
- A value its minting pod no longer holds while alive (evicted under `--max-params` or `--max-state-bytes`) is not answered by the pods that still hold it.

## NATS outages

A pod never makes its clients wait for NATS. Publishes queue for the NATS connection; while NATS is slow or away, up to 8 MiB of them wait, and past that they are dropped (counted in `clasp_bus_dropped_publishes_total`) rather than holding up the client. Bus subscribe and unsubscribe calls also run on their own task, so SUBSCRIBE, UNSUBSCRIBE and disconnects complete at once.

While the connection is down, or NATS has not taken a publish for a quarter of a second, the pod holds what its clients publish by signal type, and sends only what is still worth having once NATS takes publishes again:

- Params: the latest value of each address. Other pods apply a SET only if it is newer than what they hold, so the older ones would only replay old values to their subscribers, a fader's whole minute of moves in a burst.
- Events, timelines, a gesture's end or cancel, and the pod's own cluster messages: kept in order, but dropped once older than `--nats-max-event-age` seconds (default 5).
- Stream samples and a gesture's start and moves: dropped.

Dropped ones are counted in `clasp_bus_stale_publishes_total`, and the pod logs one line with the counts when it is back. A pod finds a dead connection within 10 to 15 s (5 s pings); the up to 256 publishes the NATS client took in that time go out when it reconnects.

When the connection comes back, the pod subscribes every subject it holds again and fetches their values from the other pods, as it does for a new subject, since writes published during the outage never reached it. Events published during the outage are lost unless their addresses are logged with `--replay-pattern`.

At startup the relay waits up to 60 seconds for NATS. `--nats-url` takes several servers separated by commas; the client connects to one and fails over to the others.

## Presence and direct messages

A P2P signal (`/clasp/p2p/signal/{session}`) for a session on another pod goes to that pod's own mailbox subject on NATS. The mailbox lives outside the address space, so no subscriber on any pod, including one subscribed to `/**`, can observe a signal meant for someone else.

In a cluster a session id ends in a token of its pod's id (`<uuid>.<16 hex digits>`, a hash that does not reveal the pod id), and the mailbox is named by that token, so a pod sends a signal to the right mailbox without asking anyone where the session is. That needs only NATS.

With `--redis-url`, each pod also records which of its sessions are connected to it, refreshes them every `--presence-heartbeat` seconds in one batch, and leaves them to expire after `--presence-ttl` seconds; the sending pod then asks the store instead of reading the token. Writes are fenced: a pod only refreshes or removes entries it still owns, so a stale pod cannot erase a newer owner. If the store reports that another pod owns one of this pod's sessions, the local session is closed. What Redis adds is the 404 for a session whose pod crashed: without it, a signal for such a session is lost silently, as at-most-once delivery allows. It costs a Redis write for every connection.

| Situation | What the sender sees |
|---|---|
| Target on the same pod | Delivered |
| Target on another pod | Delivered through its mailbox |
| Target unknown to presence, or (without Redis) an id with no pod token, or this pod's token but gone | Error 404 |
| Presence store or bus unavailable | Error 501 |
| Target's pod crashed, entry not yet expired (or, without Redis, at all) | Nothing: the signal is lost |

Direct messages are at most once. After a pod crashes, its sessions stay registered for up to `--presence-ttl` seconds, and signals sent to them in that window are lost; without Redis, signals to them are always lost, though their clients reconnect elsewhere with new ids.

Sessions do not resume. A client that reconnects, to the same pod or another one, gets a new session id; peers learn it from its next announce. Events on logged addresses are the exception: see [Event replay](#event-replay).

## Event replay

Start every pod with the same `--replay-pattern` list and the Events published to those addresses go into one JetStream stream, `CLASP_EVENTS`. Every pod delivers them from the stream in the same order, and a client that reconnects to any pod with a resumable subscription gets the ones it missed. See [Event Replay](../core/replay.md).

```bash
clasp-relay --nats-url nats://nats.internal:4222 \
  --replay-pattern '/chat/**' --replay-max-age 600 --replay-max-bytes 256M --replay-replicas 3
```

- NATS must run with JetStream. The shipped config enables it for the `CLASP` account with `store_dir` `/data/jetstream`; put that on a persistent volume.
- The first pod creates the stream; later pods update it to their flags, so keep the flags the same on every pod. `--replay-replicas` above 1 needs a NATS cluster with at least that many servers.
- If you rename the stream with `--replay-stream`, change the stream name in the JetStream API permissions of the NATS config too.
- A logged event goes through the stream only, not over the signal bus, so it reaches subscribers on every pod, including the one it was published on, after a JetStream round trip. If the stream cannot store it the publisher gets ERROR 503 and nobody receives it.
- Each pod reads from the stream only the namespaces (first address segments) its subscriptions can match, up to 128 of them, and reads everything past that or for a pattern whose first segment is a wildcard. With [namespace affinity](#namespace-affinity) a pod reads its share of the events, not all of them. The first SUBSCRIBE on a pod in a namespace it does not read yet waits for the pod to start reading it, a few milliseconds; a subscription made through the MQTT or OSC adapter or by a federation peer does not wait, and can miss the events of those milliseconds.
- If a pod cannot read the stream, its resumable subscribers are disconnected with ERROR 503 and resume elsewhere.
- Payloads are kept on the NATS server for `--replay-max-age`.

## Load balancing

WebSocket connections are long-lived, so the load balancer only spreads new connections. Any pod accepts any client; sticky sessions are not required. On SIGTERM a pod reports not ready on `/readyz`, stops accepting, closes its sessions and exits as soon as they are gone, up to `--drain-timeout`. Clients reconnect to another pod. Set the orchestrator's termination grace period above `--drain-timeout`.

### Namespace affinity

Optional, for performance only. When the clients that share a namespace are on one pod, a write reaches its readers on that pod without crossing NATS, fewer pods hold each subject, and fewer pods read that namespace's logged events ([Event replay](#event-replay)). The relay ignores the path and query of the URL a client connects to, so put the namespace in the query and have the load balancer hash on it with consistent hashing:

```nginx
upstream clasp {
    hash $arg_ns consistent;
    server relay-1:7330;
    server relay-2:7330;
}
```

```
# HAProxy
backend clasp
    balance url_param ns
    hash-type consistent
    server relay-1 relay-1:7330
    server relay-2 relay-2:7330
```

On Kubernetes with ingress-nginx, the annotation `nginx.ingress.kubernetes.io/upstream-hash-by: "$arg_ns"` does the same. Clients then connect to `wss://relay.example.com/?ns=studio-a`. A client without `ns` is placed as any other. Nothing depends on where a client lands: when a pod goes away its clients reconnect to the others, and consistent hashing moves only that pod's share.

### Parameters in NATS

With `--state-backend kv`, the cluster's parameters are kept in NATS JetStream key-value buckets `clasp-params-00` to `clasp-params-15`, spread by a hash of the first address segment. The buckets, not any pod, then hold every value: a value survives every pod restarting, and a pod reads what it does not hold from the buckets instead of asking the other pods.

- Writes go to the other pods over the bus at once, as with `memory`. Each pod also writes its clients' values back to the buckets every 50 ms, one per address, keeping the newer of the stored and the written value by revision. The write is a compare-and-set, so two pods writing one address at once cannot leave the older value. If the stored value is newer, the writing pod takes it.
- A pod that starts to need a subject reads the values under it from the buckets (the late-joiner fetch above is off), and so does a pod whose NATS connection came back. It reads them again half a second later, for a value another pod set just before this pod subscribed: that SET reached neither the new subscription nor, until the other pod's next write-back, the buckets. A subject asked for again while its read runs gets one more read, and a pod runs at most four bucket reads at once, so clients subscribing in a loop cannot flood NATS. If a bucket does not answer, the values from the others still apply, and the read is retried.
- A GET reads the address from the buckets first, waiting at most a second, so it answers the newest value on any pod, subscribed or not. If the buckets do not answer in time, the pod's own value is used, and at once while the pod's NATS connection is down. A SET with an expected revision reads the address the same way first when the pod's copy may be old: when the pod holds none, or when no subscriber on the pod watches the address, since other pods' writes to it then never reach the pod. Where a subscriber on the pod watches it, the pod's copy is checked, as other pods' writes reach it over NATS sooner than the buckets. The check is not atomic across pods: two pods can accept the same revision at nearly the same moment, unless the address is [strict](#strict-params).
- A pod keeps in memory only the parameters its subscribers may need: those under the NATS subjects it subscribes to, those set or read in from the buckets in the last `--param-cache-keep` seconds (default 30), and locked ones. It drops the rest every few seconds, since the buckets hold them, so a pod's memory follows its subscriptions instead of every value its clients ever wrote. A client that subscribes later gets them from the buckets with its subject's read, and a GET reads the buckets anyway. What reads only the pod's memory sees fewer: a rule condition on an address no subscriber on that pod watches, `--welcome-snapshot full`, and the snapshot a new subscription gets at once (the rest follows from the buckets a moment later, as values from other pods already did). `--param-cache-keep 0` keeps every parameter. Drops are counted in `clasp_param_cache_evictions_total`. A pod drops nothing while its NATS connection is down or before a value's write-back is stored.
- A parameter's TTL becomes a per-key TTL in the bucket, counted from its last write, and the NATS server removes the value when it runs out. That is the SET's own `ttl`, else the one an earlier SET gave the parameter (as on the pod), else `--param-ttl`; a parameter set with a TTL of `never` (or a relay started with `--no-ttl`) stays. A TTL of 0 becomes one second, the shortest NATS takes. Reads do not refresh a TTL in the bucket, so a value only read for longer than its TTL leaves the bucket even while a pod still holds it.
- A pod that stops cleanly (SIGTERM) writes what is still queued before it exits. A value set less than 50 ms before a pod crashes may not reach the buckets; the pods that got it over the bus still hold it until they drop it as above.

It needs NATS 2.11 or later with JetStream (per-key TTLs), and the account permissions in `deploy/relay/config/nats-cluster.conf`. On a three-server NATS cluster pass `--kv-replicas 3` to every pod. The first relay to start creates the buckets; later ones open them as they are, so settings an operator changes on a bucket (replicas, `max_bytes`) stay. A bucket without per-key TTLs gets them, since the relay's writes use them.

All parameters of one namespace (first address segment) live in one bucket, so every write-back to that namespace goes through one JetStream stream, replicated by one Raft group and led by one NATS server. On three NATS servers on one machine, with three replicas and five pods writing back, one bucket took 19,000 to 30,000 writes a second; the same load spread over all 16 buckets took 14,000 to 22,000, since each stream does its own Raft work. So an app with one namespace is not limited by its single bucket so much as by the NATS servers' CPU: on three `s-2vcpu-4gb` droplets (shared CPUs) at 2,000 writes a second, one replica fell far behind and reads timed out after faults. While a bucket has no leader (after a NATS server fails, until a new one is elected), reads and write-backs of its namespaces wait; other buckets go on. To measure your own NATS servers with this load, run `cargo run --release -p clasp-bus --features nats --example kv_load -- --url nats://HOST:4222 --replicas 3 --buckets 1` (it makes its own buckets and deletes them at the end).

### Strict params

With `--state-backend kv`, `--strict-params PATTERN` (repeatable) makes the writes to matching addresses go through the buckets. A SET, a SET in a bundle, an MQTT PUBLISH, an OSC message or a triggered rule's SET to such an address is checked against the value the buckets hold: its expected revision and any lock. It gets a revision above the stored one, and it is stored with a compare-and-set on the bucket entry. If another write got there first, it is checked again. Only once it is stored is it applied on the pod, delivered and acknowledged. So:

- of several writers on any pods that expect the same revision, exactly one is taken; the others get ERROR 400;
- a lock taken through one pod keeps every other session out, on every pod (ERROR 401), until its holder sets the param with `unlock` or its session ends;
- the buckets hold a strict write before it is acknowledged, so it is not lost if the pod dies.

A lock lasts `--strict-lock-lease` seconds (default 30) after it was taken or last renewed. The holder's pod renews it every third of that while the session lasts, and the holder's own writes renew it. So a lock outlives a pod that dies, or loses NATS, by at most one lease. Leases are wall clock times, so keep pods' clocks in sync, as cluster revisions already need. A renewal rewrites the bucket entry, so a locked parameter's TTL counts from its last renewal: it does not expire while its lock is held.

The cost is a bucket read and a write (two NATS round trips) before a strict write is answered. It is refused with ERROR 501 at once while the pod's NATS connection is down, and after 2 seconds if the buckets do not answer: a strict write never falls back to the pod's memory. A write that keeps losing races to other writers of the same address gets ERROR 501 too, after ten tries. So use strict params for addresses that are written now and then and must not conflict, such as a fixture's owner or a booking, not for a fader many clients move at once. Give every pod the same patterns.

Not strict: `on_interval` rules, which run on every pod and write on each pod alone, and the writes a [federation](../server/federation.md) leaf takes from its hub.

## Limits and known gaps

- **The bus is trusted.** See [Securing NATS](#securing-nats). A pod delivers what arrives on NATS without checking scopes or write rules again, because the sending pod already did. Anyone who can publish to NATS can inject signals and parameter values into every pod, including into a single session through its mailbox, and can pin an address by sending a revision near the ceiling (revisions above 2^53 - 1 are rejected; there is no check against the receiving pod's clock, because a pod with a slow clock must still adopt writes from the rest of the cluster). Keep NATS on a private network that only relay pods reach, and turn on authentication and TLS (`--nats-user`/`--nats-password`, `--nats-token` or `--nats-creds`; `--nats-require-tls`).
- **Scopes are fixed per connection.** A token's scopes are read at HELLO. A session closes when its token expires. A session whose token now grants different scopes is closed at the next `--token-recheck` pass, and one whose token was revoked at the second pass, so a revoked token is served for at most two recheck periods.
- **CPSK tokens are per pod.** Tokens issued by `--auth-port` live in the memory of the pod that issued them, so a client that logs in on one pod and connects to another is rejected, and every token is lost when its pod restarts. In a cluster, start every pod with the same `--token-signing-key`: the auth endpoints then issue [signed tokens](../auth/cpsk.md#signed-tokens-for-a-cluster) that every pod accepts without a shared store. They cannot be revoked before they expire. [Capability tokens](../auth/capability-tokens.md) also work on every pod; issue them with `--subject` so app config write rules can check them, since a token without a subject is refused on every path a rule covers.
- **The bus is at most once.** A signal published while a pod is disconnected from NATS, or dropped because a pod cannot keep up (logged as a slow-consumer event), is not redelivered to that pod. Events on `--replay-pattern` addresses go through JetStream instead and are not lost this way.
- **No strong read.** With `--state-backend memory` a GET reads the local pod's state; with `kv` it reads the buckets, which a write reaches up to 50 ms after the SET. A subscriber on a pod that had no interest gets values held elsewhere a moment after its snapshot (see [Late joiners](#late-joiners)); with `kv`, a value set elsewhere in the last moments before it subscribed can take half a second more.
- **Bus subjects grow with distinct patterns.** Each distinct subscription pattern on a pod costs it one or two NATS subscriptions, released when the last client using the pattern leaves. If clients may subscribe to many distinct patterns, cap it per pod with `--max-bus-subjects`; past the cap, new patterns get ERROR 429.
- **`--persist` is per pod.** Each pod restores its own snapshot file, so pods can start out disagreeing. The relay warns when it is combined with `--nats-url`, and refuses it with `--state-backend kv`, whose buckets already keep every value.
- **Docker.** The `deploy/relay` Dockerfile builds from the crates published on crates.io, so until the crates this version depends on are published it cannot build this version. Build the image from the repository root instead (`docker build -t clasp-relay .`), which compiles this checkout.

## Next steps

- [Scaling and Tuning](scaling.md): host limits and backpressure for each pod.
- [Relay CLI reference](../reference/relay-cli.md): every cluster flag.
- [Architecture](../concepts/architecture.md): how the router, state and bus fit together.
