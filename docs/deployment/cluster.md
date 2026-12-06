---
title: Running a Cluster
description: Run several relays as one cluster over NATS, with optional Redis presence and DefraDB state
order: 8
---

# Running a Cluster

A cluster is several identical relay processes (pods) behind a load balancer that act as one relay. A client connects to any pod. A signal published on one pod reaches matching subscribers on every pod. Adding pods adds capacity.

A cluster is not federation. Federation links separate sites, each with its own namespace and its own authority. A cluster is one logical relay spread over several processes, usually in one network. You can federate clusters.

## What you need

| Component | Required | Role |
|---|---|---|
| NATS | yes | The signal bus between pods. JetStream only with `--replay-pattern` ([Event replay](#event-replay)) |
| Redis 6.2+ or Valkey | no | Session presence, for P2P signals to a session on another pod |
| DefraDB | no | One durable parameter store shared by all pods |

Build the relay with the backends you use. `full` includes all of them; each stays dormant until selected at runtime. A build with `full` or `presence-redis` needs Rust 1.88 or later.

| Cargo feature | Enables |
|---|---|
| `nats` | `--nats-url` and the `--nats-*` auth flags |
| `presence-redis` | `--redis-url`, `--presence-ttl`, `--presence-heartbeat` (includes `nats`) |
| `defra-state` | `--state-backend defra` |

```bash
cargo build --release --features full

# Every pod runs the same command
NATS_URL=nats://nats.internal:4222 NATS_USER=relay NATS_PASSWORD=... \
REDIS_URL=redis://redis.internal:6379 \
clasp-relay --pod-id "$HOSTNAME" --health-port 8080
```

See the [Relay CLI reference](../reference/relay-cli.md) for every flag.

## Securing NATS

Every pod trusts what arrives on NATS, so NATS is the cluster's security boundary. The repository ships a server config for it, `deploy/relay/config/nats-cluster.conf`:

- Relay pods log in as the `relay` user of a dedicated `CLASP` account. Other users of the same server cannot see CLASP traffic.
- That user may publish and subscribe only on `clasp.>` (signals) and `clasp-direct.>` (per-pod mailboxes), plus what the event log needs: publishing on `clasp-log.>` and the JetStream API subjects of the `CLASP_EVENTS` stream, and replies on `_INBOX.>`. The relay needs nothing else.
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
- P2P announces.
- P2P signals to a session on another pod, when presence is configured.

These do not:

- Traffic entering through the MQTT and OSC adapters.
- SETs and PUBLISHes produced by rule-engine actions.

## Parameters and revisions

A SET that arrives from another pod is applied to local state only if it is newer, then delivered to local subscribers. In a cluster, "newer" is decided by a hybrid revision clock:

- A pod mints a revision as the larger of the previous revision plus one and the current wall clock in microseconds. A pod with no history of an address therefore writes above any earlier write anywhere, as long as clocks are roughly in sync.
- When two writes carry the same revision, the one from the higher pod id wins on every pod.

So all pods that receive a set of writes settle on the same value, and a client that reconnects to another pod and writes again is not ignored. A single relay without a bus keeps the plain revision counter (1, 2, 3).

What this does not give you:

- Delivery follows interest. With the default `--state-backend memory`, a pod holds a parameter only if one of its clients was subscribed to it when it was written. A GET, or the snapshot sent on SUBSCRIBE, on a pod that had no interest at the time can miss the value. Use `--state-backend defra` so every pod reads one durable store.
- If clocks drift apart by more than the gap between two writes to the same address, the pod with the faster clock wins.
- Locks (`ConflictStrategy::Lock`) are held per pod. A newer write from another pod replaces a value locked locally.

## Presence and direct messages

With `--redis-url`, each pod records which of its sessions are connected to it, refreshes them every `--presence-heartbeat` seconds in one batch, and leaves them to expire after `--presence-ttl` seconds. Writes are fenced: a pod only refreshes or removes entries it still owns, so a stale pod cannot erase a newer owner. If the store reports that another pod owns one of this pod's sessions, the local session is closed.

A P2P signal (`/clasp/p2p/signal/{session}`) for a session on another pod goes to that pod's own mailbox subject on NATS. The mailbox lives outside the address space, so no subscriber on any pod, including one subscribed to `/**`, can observe a signal meant for someone else.

| Situation | What the sender sees |
|---|---|
| Target on the same pod | Delivered |
| Target on another pod | Delivered through its mailbox |
| Target unknown to presence | Error 404 |
| Presence store or bus unavailable | Error 501 |
| Target's pod crashed, entry not yet expired | Nothing: the signal is lost |

Direct messages are at most once. After a pod crashes, its sessions stay registered for up to `--presence-ttl` seconds, and signals sent to them in that window are lost. Without `--redis-url`, a signal reaches sessions on the same pod only.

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
- If a pod cannot read the stream, its resumable subscribers are disconnected with ERROR 503 and resume elsewhere.
- Payloads are kept on the NATS server for `--replay-max-age`.

## Load balancing

WebSocket connections are long-lived, so the load balancer only spreads new connections. Any pod accepts any client; sticky sessions are not required. On SIGTERM a pod reports not ready on `/readyz`, stops accepting, closes its sessions and exits as soon as they are gone, up to `--drain-timeout`. Clients reconnect to another pod. Set the orchestrator's termination grace period above `--drain-timeout`.

## Limits and known gaps

- **The bus is trusted.** See [Securing NATS](#securing-nats). A pod delivers what arrives on NATS without checking scopes or write rules again, because the sending pod already did. Anyone who can publish to NATS can inject signals and parameter values into every pod, including into a single session through its mailbox, and can pin an address by sending a revision near the ceiling (revisions above 2^53 - 1 are rejected; there is no check against the receiving pod's clock, because a pod with a slow clock must still adopt writes from the rest of the cluster). Keep NATS on a private network that only relay pods reach, and turn on authentication and TLS (`--nats-user`/`--nats-password`, `--nats-token` or `--nats-creds`; `--nats-require-tls`).
- **Scopes are fixed per connection.** A token's scopes are read at HELLO. A session closes when its token expires. A session whose token now grants different scopes is closed at the next `--token-recheck` pass, and one whose token was revoked at the second pass, so a revoked token is served for at most two recheck periods.
- **CPSK tokens are per pod.** Tokens issued by `--auth-port` live in the memory of the pod that issued them, so a client that logs in on one pod and connects to another is rejected, and every token is lost when its pod restarts. In a cluster, start every pod with the same `--token-signing-key`: the auth endpoints then issue [signed tokens](../auth/cpsk.md#signed-tokens-for-a-cluster) that every pod accepts without a shared store. They cannot be revoked before they expire. [Capability tokens](../auth/capability-tokens.md) also work on every pod; issue them with `--subject` so app config write rules can check them, since a token without a subject is refused on every path a rule covers.
- **The bus is at most once.** A signal published while a pod is disconnected from NATS, or dropped because a pod cannot keep up (logged as a slow-consumer event), is not redelivered to that pod. Events on `--replay-pattern` addresses go through JetStream instead and are not lost this way.
- **No strong read.** A GET reads the local pod's state.
- **Bus subjects grow with distinct patterns.** Each distinct subscription pattern on a pod costs it one or two NATS subscriptions, released when the last client using the pattern leaves. If clients may subscribe to many distinct patterns, cap it per pod with `--max-bus-subjects`; past the cap, new patterns get ERROR 429.
- **`--persist` is per pod.** Each pod restores its own snapshot file, so pods can start out disagreeing. The relay warns when it is combined with `--nats-url`.
- **Docker.** The relay Dockerfile builds from the crates published on crates.io. Until the crates this version depends on are published, it cannot build this version at all, cluster backends or not. Build the relay from this repository with Cargo (`cd deploy/relay && cargo build --release --features full`, Rust 1.88 or later) and package that binary.

## Next steps

- [Scaling and Tuning](scaling.md): host limits and backpressure for each pod.
- [Relay CLI reference](../reference/relay-cli.md): every cluster flag.
- [Architecture](../concepts/architecture.md): how the router, state and bus fit together.
