# CLASP Relay Server

A standalone CLASP relay server supporting multi-protocol communication, authentication, persistence, federation, and server-side automation.

## Quick Start

### Option 1: Docker

```bash
cd deploy/relay
docker build -t clasp-relay .
docker run -p 7330:7330 clasp-relay

# Test
wscat -c ws://localhost:7330 -s clasp
```

The Dockerfile builds `--features full` from the crates published on
crates.io, not from this repository. Until the crates this version depends on
(`clasp-router` with the cluster features, `clasp-bus`, `clasp-presence`) are
published, the image cannot be built from this version of the source. Build
the image from the repository root instead (`docker build -t clasp-relay .`
there), which compiles this checkout, or build with Cargo (Option 2).

### Option 2: Cargo

```bash
cd deploy/relay
cargo run --release

# With all features
cargo run --release --features full
```

`deploy/relay` is its own Cargo workspace and builds against the crates in this
repository through `[patch.crates-io]`. The relay needs Rust 1.89
or later (its SQLite library, rusqlite 0.44, requires it), and 1.95 with the
`bridges` feature, which `full` includes (the BACnet bridge's crates).

### Option 3: DigitalOcean App Platform

```bash
doctl auth init
doctl apps create --spec deploy/relay/digitalocean/app.yaml
```

## Architecture

```
Internet -> TLS (443) -> Load Balancer -> clasp-relay (7330)
                                      -> auth HTTP  (7350)
```

The relay runs a CLASP router that provides:
- CLASP binary protocol over WebSocket
- State management with revisions
- Pattern-based subscriptions (`*`, `**`)
- Optional CPSK authentication with scoped permissions
- Optional capability token (Ed25519 delegatable) validation
- Optional entity registry with REST API
- Optional journal-based persistence and REPLAY queries
- Optional server-side rules engine
- Optional federation (multi-site state sync)
- Optional clustering: several relays behind a load balancer share a NATS signal bus
- Optional event log for resumable subscriptions (`--replay-pattern`)

## Features

Features are opt-in via Cargo feature flags. Default features: `websocket`, `rendezvous`.
The relay ignores a flag that needs a feature it was built without (`--journal`, `--mqtt-port`, `--metrics-port`, `--rules` and the like), as 4.5 did, and logs a warning that names the feature. The cluster flags (`--nats-url`, `--state-backend defra`, `--redis-url`) and `--journal-backend defra` without their feature stop it at startup instead, as do `--console`, `--announce` and `--bridges`, which 4.5 did not have.

| Feature | Flag | What it enables |
|---------|------|-----------------|
| Journal | `journal` | SQLite/memory state persistence, REPLAY queries |
| Capabilities | `caps` | Delegatable Ed25519 capability tokens (`cap_` prefix) |
| Registry | `registry` | Persistent entity identity with REST API (`ent_` tokens) |
| Rules | `rules` | Server-side reactive automation (OnChange, OnThreshold, OnEvent, OnInterval) |
| Bridges | `bridges` | Protocol bridges the relay runs itself (`--bridges`, or the console's Bridges page): OSC, Art-Net, sACN, DMX over USB serial, MQTT, WebSocket, HTTP, Socket.IO |
| MIDI bridges | `bridges-midi` | MIDI too (needs ALSA on Linux); includes `bridges` |
| Federation | `federation` | Multi-site state sync via leaf-hub topology |
| DefraDB journal | `defra` | DefraDB journal backend (`--journal-backend defra`); includes `journal` |
| NATS signal bus | `nats` | Cross-pod signal delivery for a cluster of relays (`--nats-url`) |
| DefraDB state | `defra-state` | Durable, shared parameter state (`--state-backend defra`) |
| Redis presence | `presence-redis` | Session presence (`--redis-url`): 404 for P2P signals to sessions on a crashed pod; includes `nats` |
| Full | `full` | All features but `bridges-midi`, including `bridges`, `nats`, `defra-state` and `presence-redis` |

`full` carries the cluster backends so one binary serves a single node and a
cluster alike. They add build time and a few MB, and do nothing until selected
at runtime with `--nats-url`, `--state-backend defra` or `--redis-url`.

```bash
# Build with specific features
cargo build --release --features journal,rules

# Build with everything
cargo build --release --features full
```

## Configuration

### CLI Options

```
clasp-relay [OPTIONS]

Core:
  -p, --ws-port <PORT>         WebSocket listen port [default: 7330]
      --host <HOST>            Listen host [default: 0.0.0.0]
  -n, --name <NAME>            Server name [default: CLASP Relay]
  -v, --verbose                Enable verbose logging
      --max-sessions <N>       Maximum clients [default: 1000]
      --max-subscriptions <N>  Maximum subscriptions per client [default: 1000]
      --max-queued-bytes <N>   Bytes of droppable messages queued for one
                               WebSocket client before its drop policy
                               applies [default: 1048576]
      --max-queued-messages <N>
                               Messages queued for one WebSocket client
                               before its drop policy applies [default: 256]
      --rate-limit <N>         Operations per second per client, 0 = off [default: 1000]
      --rate-burst <N>         Burst above --rate-limit, 0 = twice it [default: 0]
      --session-timeout <SEC>  Idle time before a session is probed with PING;
                               closed with ERROR 502 if nothing comes back
                               [default: 300, 0 disables]
      --no-websocket           Disable WebSocket
      --announce               Announce the relay on the local network over mDNS
                               (requires --features announce)

Protocols:
      --quic-port <PORT>       Enable QUIC (requires --features quic, --cert, --key)
      --mqtt-port <PORT>       Enable MQTT server (requires --features mqtt-server)
      --mqtt-namespace <NS>    MQTT namespace prefix [default: /mqtt]
      --osc-port <PORT>        Enable OSC server (requires --features osc-server)
      --osc-namespace <NS>     OSC namespace prefix [default: /osc]
      --cert <PATH>            TLS certificate file (PEM), for QUIC, --mqtt-tls and --ws-tls
      --key <PATH>             TLS private key file (PEM), for QUIC, --mqtt-tls and --ws-tls
      --ws-tls                 Serve WebSocket over TLS (wss://) with --cert and --key
      --mqtt-tls               Serve MQTT over TLS (MQTTS) with --cert and --key
      --allow-plaintext-mqtt   Serve MQTT without TLS on an authenticated relay, without a warning
      --allow-unauthenticated-osc  Serve OSC on an authenticated relay, without a warning
      --allow-anonymous-mqtt   Let MQTT clients without a password in, with read and write on the MQTT namespace
      --mqtt-anonymous-scopes <SCOPES>  Scopes for MQTT clients without a password (implies the above)

TTL:
      --param-ttl <SEC>        Parameter TTL [default: 3600]
      --signal-ttl <SEC>       Signal TTL [default: 3600]
      --no-ttl                 Disable all TTL expiration

Auth:
      --auth-port <PORT>       Auth HTTP server port (enables authentication)
      --auth-db <PATH>         Auth user database path [default: relay-auth.db]
      --cors-origin <ORIGIN>   Allowed CORS origin(s), comma-separated
                               [default: unset, which allows any origin]
      --no-guest               Turn off /auth/guest
      --no-register            Turn off /auth/register (logins still work)
      --trusted-proxy <CIDR>   Reverse proxy whose X-Forwarded-For names the client
                               for the auth rate limits (repeatable)
      --admin-token <PATH>     Admin token file (read, or generated if missing).
                               A file without a cpsk_ token gives no admin
                               token, with a warning (deprecated)
      --token-ttl <SEC>        Lifetime of issued tokens, at least 1; 0 is read
                               as a year, with a warning (deprecated)
                               [default: 86400]
      --token-audience <NAME>  Deployment name required in signed and entity tokens
      --entity-token-max-age <SECS>  Oldest entity token accepted [default: 30 days]
      --token-recheck <SEC>    Revalidate live sessions' tokens [default: 15]

Persistence:
      --persist <PATH>         State snapshot file path
      --persist-interval <SEC> Snapshot interval, at least 1; 0 is read as 30,
                               with a warning (deprecated) [default: 30]

Rendezvous:
      --rendezvous-port <PORT> WAN discovery port, 0 = off [default: 0]
      --rendezvous-ttl <SEC>   Device registration TTL [default: 300]

Journal (requires --features journal):
      --journal <PATH>         SQLite journal path
      --journal-memory         Use in-memory journal (lost on restart)
      --journal-backend <B>    sqlite or defra [default: sqlite]. defra needs
                               --features defra and --journal to turn the
                               journal on (its path is then unused)
      --journal-max-entries <N>
                               Most entries kept, 0 = no limit
                               [default: 1000000, or 100000 in memory]
      --defra-url <URL>        DefraDB base URL, for the journal and the state
                               backend; the relay adds /api/v0/graphql
                               [default: http://localhost:9181]

State (defra requires --features defra-state, kv --features nats):
      --state-backend <B>      Parameter state: memory, defra or kv [default: memory].
                               defra stores state in DefraDB at --defra-url;
                               kv in NATS JetStream key-value buckets
                               (needs --nats-url, NATS 2.11+).
      --kv-replicas <N>        Replicas of each kv bucket: 1 on one NATS server,
                               3 on a three-server cluster [default: 1]
      --param-cache-keep <S>   With kv, seconds a param no subscriber here needs
                               stays in memory after it was last set or read
                               in; 0 keeps every param [default: 30]
      --strict-params <PAT>    With kv, writes to matching addresses are decided
                               in the buckets, so revisions and locks hold
                               across relays (repeatable)
      --strict-lock-lease <S>  Seconds a strict lock outlives a relay that dies
                               or loses NATS [default: 30]
      --max-params <N>         Most params held, 0 = no limit [default: 100000].
                               Past it, the least recently used param of the
                               namespace holding the most bytes is evicted.
      --max-state-bytes <SIZE> Most bytes the params hold, 0 = no limit; a
                               number or a size with K, M or G [default: 256M]
      --welcome-snapshot <S>   full or empty: what a new session gets after
                               WELCOME [default: empty with --nats-url, else full]

Cluster:
      --pod-id <NAME>          Pod name [env: POD_ID]. A random boot suffix is
                               always appended. Default: generated per start.
      --nats-url <URL>         NATS URL, enables the cross-pod signal bus
                               [env: NATS_URL] (requires --features nats)
      --nats-user <USER>       NATS username [env: NATS_USER]
      --nats-password <PASS>   NATS password [env: NATS_PASSWORD]
      --nats-token <TOKEN>     NATS auth token [env: NATS_TOKEN]
      --nats-creds <PATH>      NATS credentials file (.creds) [env: NATS_CREDS]
      --nats-tls-ca <PATH>     CA certificate (PEM) for the NATS server
      --nats-require-tls       Refuse to talk to NATS without TLS
      --nats-max-event-age <SECS>
                               While NATS is down, how long an event may wait;
                               older ones are dropped (params are sent as their
                               latest value, samples dropped) [default: 5]
      --max-bus-subjects <N>   Most NATS subjects this pod subscribes to for its
                               clients, 0 = no limit; past it a SUBSCRIBE to a
                               new pattern gets ERROR 429 [default: 0]
      --no-bus-state-sync      Do not fetch param values from other pods when
                               this pod starts to need a NATS subject

Presence (requires --features presence-redis and --nats-url):
      --redis-url <URL>        Redis URL for session presence [env: REDIS_URL]
      --presence-ttl <SECS>    Presence entry lifetime [default: 30]
      --presence-heartbeat <SECS>
                               Heartbeat interval, below the TTL [default: 15]

Event replay:
      --replay-pattern <PAT>   Log Events on this pattern for resumable
                               subscriptions (repeatable). In memory on one
                               relay; a JetStream stream with --nats-url.
      --replay-max-age <SEC>   Oldest logged event kept [default: 600]
      --replay-max-bytes <N>   Most bytes kept, K/M/G suffix allowed [default: 64M]
      --replay-stream <NAME>   JetStream stream name [default: CLASP_EVENTS]
      --replay-replicas <N>    JetStream stream replicas [default: 1]

Capabilities (requires --features caps and --auth-port):
      --trust-anchor <PATH>    Trust anchor public key file (repeatable)
      --cap-max-depth <N>      Max delegation chain depth [default: 5]
      --token-signing-key <PATH>
                               Auth endpoints issue signed rtk_ tokens that every
                               relay with the same key accepts
      --token-verify-key <PATH>
                               Extra key whose signed tokens are accepted
                               (repeatable, for key rotation)

Registry (requires --features registry and --auth-port):
      --registry-db <PATH>     SQLite entity registry database

Rules (requires --features rules):
      --rules <PATH>           JSON file containing rule definitions

Bridges (requires --features bridges):
      --bridges <PATH>         JSON file of protocol bridges the relay runs:
                               OSC, Art-Net, sACN, DMX, MQTT and more on this
                               machine's network and ports. With --console and
                               no file named, kept in its data folder

Lenses (requires --features lens):
      --lenses <PATH>          JSON file of WASM lens transform mappings

App Config:
      --app-config <PATH>      Application config JSON (scopes, write rules, snapshot rules).
                               Read only from this flag.

Federation (requires --features federation):
      --federation-hub <URL>   Hub WebSocket URL for leaf mode
      --federation-id <ID>     Local router identity
      --federation-namespace <PAT>  Owned namespace pattern (repeatable)
      --federation-token <TOK> Auth token for hub connection

Operations:
      --metrics-port <PORT>    Prometheus /metrics port (requires --features metrics)
      --metrics-host <ADDR>    Address of /metrics [default: 127.0.0.1]
      --health-port <PORT>     /healthz and /readyz port
      --health-host <ADDR>     Address of /healthz, /readyz [default: 127.0.0.1]
      --admin-port <PORT>      Admin API port: revoke, entities, journal
                               (needs --auth-port)
      --admin-host <ADDR>      Address of the admin API [default: 127.0.0.1]
      --drain-timeout <SEC>    Upper bound on the shutdown drain [default: 30]
```

### Examples

```bash
# Default (WebSocket only, no auth)
clasp-relay

# With authentication
clasp-relay --auth-port 7350 --app-config config/chat.json

# With auth + journal persistence
clasp-relay --auth-port 7350 --app-config config/chat.json --journal ./journal.db

# With app-specific config (chat, etc.)
clasp-relay --auth-port 7350 --app-config config/chat.json

# With rules engine
clasp-relay --auth-port 7350 --app-config config/chat.json --rules ./rules.json

# With entity registry
clasp-relay --auth-port 7350 --registry-db ./registry.db --no-guest --no-register

# With federation (leaf connecting to hub)
clasp-relay --federation-hub ws://hub:7330 --federation-namespace "/local/**"

# Multi-protocol with QUIC
clasp-relay --mqtt-port 1883 --osc-port 8000 --quic-port 7331 --cert cert.pem --key key.pem

# Kitchen sink
clasp-relay --auth-port 7350 --app-config config/chat.json --journal ./journal.db --registry-db ./registry.db \
  --rules ./rules.json --trust-anchor ./anchor.pub
```

### TTL Configuration

Parameters and signals expire after 1 hour (3600s) by default:

```bash
clasp-relay --param-ttl 300 --signal-ttl 300   # 5 minute TTL
clasp-relay --no-ttl                             # Disable TTL
```

### Multi-Protocol

When multiple protocols are enabled, they share the same router state:
- MQTT client publishing to `sensors/temp` is received by WebSocket subscribers on `/mqtt/sensors/**`
- OSC messages to `/synth/volume` reach subscribers on `/osc/synth/**`

### Environment Variables

| Variable | Description |
|----------|-------------|
| `RUST_LOG` | Log level: error, warn, info, debug, trace |
| `LOG_FORMAT` | Set to `json` for structured JSON logs |
| `POD_ID` | Same as `--pod-id` |
| `NATS_URL` | Same as `--nats-url` |
| `NATS_USER`, `NATS_PASSWORD` | Same as `--nats-user`, `--nats-password` |
| `NATS_TOKEN` | Same as `--nats-token` |
| `NATS_CREDS` | Same as `--nats-creds` |
| `REDIS_URL` | Same as `--redis-url` |

Command-line arguments are visible to every user of the host in `ps`. Pass NATS
and Redis secrets through the environment variables. A flag wins over its
variable when both are set.

## Running a cluster

Several relays behind a load balancer act as one when they share a NATS server.
A client connects to any pod; a signal published on one pod reaches matching
subscribers on every pod. The full guide is
[Running a Cluster](../../docs/deployment/cluster.md).

```bash
# Build once with the cluster backend (or use --features full)
cargo build --release --features nats

# Every pod runs the same command
NATS_URL=nats://nats.internal:4222 \
NATS_USER=relay NATS_PASSWORD=... \
clasp-relay --pod-id "$HOSTNAME" --health-port 8080 --health-host 0.0.0.0
```

**NATS is required.** There is no cluster mode without it. A relay given
`--nats-url` waits up to 60 seconds for NATS at startup and then refuses to
start if it is still unreachable or rejects its credentials. List several
servers of a NATS cluster separated by commas and the relay fails over
between them. Plain core NATS is enough for the signal bus. JetStream is needed
only when the relays log events for replay (`--replay-pattern`) or keep params
in key-value buckets (`--state-backend kv`, NATS 2.11+); see
[Event replay](../../docs/core/replay.md) and the shipped NATS config,
[`config/nats-cluster.conf`](config/nats-cluster.conf).

**Keep the backbone isolated and authenticated.** The bus is trusted: a pod
delivers whatever arrives on it to its subscribers without checking scopes or
write rules again, because the origin pod already did. Anyone who can publish
to NATS can therefore inject signals into every pod. Put NATS on a private
network that only the relay pods reach, never expose it to clients, and turn on
authentication (`--nats-user` with `--nats-password`, `--nats-token`, or
`--nats-creds`) and TLS (`--nats-require-tls`, with `--nats-tls-ca` for a
private CA).

**Pod ids.** Each process start gets its own pod id. Peers use it to ignore
their own messages and to suppress duplicates, so two live processes, or two
incarnations of one pod, must never share one. The relay guarantees this by
appending a random suffix: `--pod-id relay-0` runs as `relay-0-3fa9c1d2`, and
with no flag the id is `relay-<random>`. Passing the Kubernetes pod name or
`$HOSTNAME` is safe and makes logs and the NATS connection list readable. The
pod id in use is printed at startup.

**What crosses pods.** PUBLISH messages (events, streams, gestures, timelines),
parameter SETs, both of those inside bundles, and P2P announces. A parameter
SET that arrives from another pod is applied to local state when it is newer,
then delivered to local subscribers. In a cluster, revisions follow a hybrid
clock (the larger of the previous revision plus one and the wall clock in
microseconds) and ties are broken by pod id, so every pod settles on the same
value and a client that reconnects to another pod is not ignored when it
writes again.

**P2P across pods.** A P2P signal (`/clasp/p2p/signal/{session}`) for a session
on another pod goes straight to that pod's own mailbox subject on NATS, never
through the address space, so no other pod or subscriber sees it. In a cluster
a session id ends in a token of its pod's id, which names the mailbox, so this
needs only NATS.

**Presence (optional, needs Redis).** With `--redis-url`, each pod also records
which of its sessions are connected to it, refreshes them every
`--presence-heartbeat` seconds, and lets them expire after `--presence-ttl`
seconds if the pod dies. A signal for a session on a crashed pod then gets 404
instead of being lost.

```bash
cargo build --release --features presence-redis   # includes nats
NATS_URL=nats://nats.internal:4222 REDIS_URL=redis://redis.internal:6379 \
clasp-relay --pod-id "$HOSTNAME"
```

**Known limits.**

- Delivery follows interest. A pod receives from the bus only the addresses its
  own clients are subscribed to at that moment. When a pod starts to need a
  subject, it fetches the values under it from the other pods, so a late
  subscriber gets them right after its snapshot (`--no-bus-state-sync` turns
  this off). A GET without a subscription is answered from the pod's own state
  and can miss values written elsewhere. Use `--state-backend kv` (or
  `defra`) to give all pods one parameter store.
- `on_interval` rules (`--rules`) run on every pod's own timer, and their
  actions stay on that pod. Rules a write triggers run on the pod that took the
  write, and their actions reach every pod. MQTT and OSC writes reach every pod.
- `--persist` is per pod. Each pod restores its own snapshot file, so pods can
  start out disagreeing. The relay warns when it is combined with `--nats-url`,
  and refuses it with `--state-backend kv`.
- The bus is at-most-once. A signal published while a pod is disconnected from
  NATS, or dropped because a pod cannot keep up (logged as a slow-consumer
  event), is not redelivered to that pod. Events on `--replay-pattern`
  addresses go through a JetStream stream instead and are not lost this way.
- Direct messages are at-most-once. A P2P signal sent to a session whose pod
  has just crashed is lost until that pod's presence entries expire
  (`--presence-ttl`); after that the sender gets a 404.
- Sessions do not resume. A client that reconnects, to the same pod or another
  one, gets a new session id. A resumable subscription on a `--replay-pattern`
  address does get the events it missed. Locks (`ConflictStrategy::Lock`) and
  expected revisions are checked on the writer's pod and are not coordinated
  across pods, except on addresses that match `--strict-params` (with
  `--state-backend kv`).
- Tokens issued by `--auth-port` are CPSK tokens held in the issuing pod's
  memory unless every pod runs with the same `--token-signing-key`.

**Shutdown.** On SIGTERM a pod reports not ready on `/readyz`, stops accepting,
closes its sessions and exits as soon as they are gone. Clients reconnect to
another pod through the load balancer. Set the orchestrator's termination grace
period above `--drain-timeout`.

## Scaling and production tuning

A single tuned relay handles low thousands to low tens of thousands of
well-behaved WebSocket connections. The binary alone does not get you there: an
untuned host caps out near 1000 connections on file descriptors regardless of
the code. State these tuning assumptions next to any capacity figure you publish.

### File descriptors (the first ceiling)

Every connection consumes a file descriptor. The default soft limit (often 1024)
caps you near 1000 connections.

- systemd unit: `LimitNOFILE=1048576`
- shell: `ulimit -n 1048576`
- Docker Compose: `ulimits: { nofile: { soft: 1048576, hard: 1048576 } }`

### Listen backlog

Raise `net.core.somaxconn` to meet or exceed your expected accept burst so the
listen backlog is not the bottleneck during connection storms (connection churn,
not idle count, is the real CPU cost at scale).

### Socket buffers (the dominant per-connection memory cost)

Per-socket send and receive buffers dominate memory at scale, so this trades RAM
for connection count. For many small-message connections, size them down rather
than up: `net.core.rmem_max`, `net.core.wmem_max`, `net.ipv4.tcp_rmem`,
`net.ipv4.tcp_wmem`.

### Conntrack (behind Docker, NAT or a stateful firewall)

Docker's published ports and firewalls such as ufw put conntrack in the path
of every connection, and the kernel sizes its table by memory: 8192 entries
on a 1 GB machine. A client behind Caddy in Docker takes two entries, so such
a host stops accepting new connections at about 4000 clients, with
`nf_conntrack: table full` in the kernel log. Raise
`net.netfilter.nf_conntrack_max` (131072 costs at most about 40 MB) and load
`nf_conntrack` at boot so the setting applies. Without conntrack in the path
this is a non-issue. A server accepting inbound on one port is not
ephemeral-port-limited by connection count (the ~64K limit is per
client-IP/server-port pair, not per server).

### State sent on connect

By default a single relay sends every new session a snapshot of every param
it may read, and each snapshot is queued for that session before the client
reads it. With 500 params in state, 20,000 clients connecting within a minute
took a 1 GB relay past its memory and it was killed. If clients get their
values through subscriptions (each SUBSCRIBE is answered with a snapshot of
what it matches), start the relay with `--welcome-snapshot empty`; a cluster
does this by default.

Example `/etc/sysctl.d/99-clasp.conf`:

```
net.core.somaxconn = 4096
net.core.rmem_max = 262144
net.core.wmem_max = 262144
# with Docker or a firewall (load nf_conntrack in /etc/modules-load.d/)
net.netfilter.nf_conntrack_max = 131072
```

## Backpressure and limits

The relay applies per-connection backpressure so one slow consumer cannot stall
the others.

- **Message size.** WebSocket messages are bounded at one CLASP frame, 65,547
  bytes. The relay binary has no flag for it; only code that embeds the router
  and builds its own `WebSocketServer` with `WebSocketConfig` can change it. An
  oversized message is rejected with a defined error and the connection is
  closed, not silently dropped.
- **Outbound queue and drop policy.** Each connection has a bounded outbound
  queue (256 messages or 1 MiB by default, whichever fills first;
  `--max-queued-messages` and `--max-queued-bytes`). When it fills, behavior
  depends on signal type:
  - Parameters coalesce to their latest value per address. You never lose the
    current value, only superseded intermediates.
  - Streams, gestures, and timelines drop the oldest queued message to keep the
    real-time tail.
  - Events are never silently coalesced. A persistently slow event consumer is
    disconnected with a 503 reason so it reconnects and resyncs rather than
    leaking events.
- **Stalled peers.** Replies and snapshots are never dropped, but once 8 MiB is
  queued for one connection, or a write makes no progress for 30 s, the
  connection is closed. A WebSocket upgrade must finish within 10 s.
- **Low latency.** TCP_NODELAY is set on all connections.
- **Graceful shutdown.** On stop the relay stops accepting and closes
  connections cleanly, draining queued writes. It exits as soon as every
  session is gone; `--drain-timeout` is the upper bound on that wait.

Behavior changes to note when upgrading: the WebSocket message limit is one
CLASP frame (16 MiB in 4.x), a connection with 8 MiB queued or a write stalled
for 30 s is closed (5.0), and a consumer
dropping a sustained flood of events is now disconnected rather than left to leak
events indefinitely.

## Security

### Authentication

Enable with `--auth-port <PORT>`. The auth HTTP server provides:

- `POST /auth/register`: create a user account (argon2 password hash) and receive a token
- `POST /auth/login`: authenticate and receive a token
- `POST /auth/guest`: receive a token for a guest id the relay chooses, with a `guest_secret` a returning guest sends back
- `POST /auth/logout`: revoke the bearer's own token

`POST /auth/revoke`, which revokes every token of a user, is on the admin port
(`--admin-port`) and takes the admin token.

The client does not choose scopes. Every token these endpoints issue, guest
tokens included, gets the scope templates from the app config (`scopes`, with
`{userId}` filled in). Anyone who can reach the auth port can get one through
`/auth/guest` or `/auth/register`, so give `--auth-port` an `--app-config`,
or turn both off with `--no-guest` and `--no-register`. **Without either, every
such token grants `read:/**` and `write:/**`**, as in 4.5, and the relay logs a
warning at startup: this default is deprecated. An app config without
`scopes` grants nothing. Keep the templates as narrow as your application
needs.

The tokens are CPSK tokens (`cpsk_<uuid>`) held in this relay's memory, or,
with `--token-signing-key`, signed `rtk_` tokens that every relay with the same
key accepts. Their lifetime is `--token-ttl`. Scopes use `action:pattern`:
- `read:/**`: SUBSCRIBE and GET on all addresses
- `write:/lights/**`: SET and PUBLISH on the lights namespace. A write scope
  does not allow SUBSCRIBE or GET.
- `admin:/**`: everything `read` and `write` allow, plus the admin API (registry, journal, revoke)
- `federation:/site-a/**`: act as a federation peer for that namespace (a hub
  leaf's token needs it, plus read and write scopes for the data)

Every connected session's token is validated again every `--token-recheck`
seconds. A session closes when its token expires (ERROR 302), at the next pass
when its scopes changed (ERROR 301), and at the second pass in a row that finds
it revoked or unknown (ERROR 300).

When authentication is on, MQTT clients on `--mqtt-port` must send a token as
the MQTT password and are held to its scopes. To let devices without a token
in, give `--allow-anonymous-mqtt` (read and write on the MQTT namespace) or
`--mqtt-anonymous-scopes` with the scopes they may have. With `--mqtt-tls` (and `--cert`
and `--key`) the MQTT port speaks only TLS (MQTTS). Without it MQTT is
plaintext, and an authenticated relay logs a warning unless given
`--allow-plaintext-mqtt`, since the tokens cross the network in the clear. The
OSC adapter has no authentication, so an authenticated relay logs a warning
about `--osc-port` unless given `--allow-unauthenticated-osc`.

### Capability Tokens

With `--features caps`, `--auth-port` and `--trust-anchor`, the relay accepts delegatable Ed25519 tokens (`cap_` prefix). A delegated token whose scopes are not covered by its parent's is rejected. Works alongside CPSK tokens via `ValidatorChain`.

### Entity Registry

With `--features registry`, `--auth-port` and `--registry-db`, entities (devices, users, services) get persistent Ed25519 identities. Entity tokens (`ent_` prefix) are validated against the registry database.

### Registry REST API

The registry REST API is served on the admin port (`--admin-port`, on 127.0.0.1 unless `--admin-host` says otherwise), never on the public auth port. All endpoints require an admin CPSK token via `Authorization: Bearer <token>` header. `GET /api/trust-anchors` is public and stays on the auth port.

| Method | Path | Description |
|--------|------|-------------|
| POST | `/api/entities` | Create entity |
| GET | `/api/entities` | List entities (?offset=0&limit=100) |
| GET | `/api/entities/{id}` | Get entity by ID |
| DELETE | `/api/entities/{id}` | Delete entity |
| PUT | `/api/entities/{id}/status` | Update entity status |

**Create entity request:**
```json
{
  "entity_type": "device",
  "name": "My Sensor",
  "public_key": "<64 hex chars, Ed25519 public key>",
  "tags": ["sensor", "temperature"],
  "namespaces": ["/sensors/**"],
  "scopes": ["write:/sensors/**"]
}
```

**Response:** `201 Created` with entity JSON including the generated `clasp:` prefixed ID.

`entity_type` is `device`, `user`, `service` or `router`.

**Auth example** (relay started with `--admin-port 7351`):
```bash
# Without token: 401 Unauthorized
curl -X GET http://localhost:7351/api/entities

# With admin token: 200 OK
curl -X GET http://localhost:7351/api/entities \
  -H "Authorization: Bearer cpsk_..."
```

## App Config

The `--app-config` flag loads a JSON file that defines application-specific behavior without writing Rust code:

- **Scopes**: per-user auth scope templates (e.g. `read:/chat/user/{userId}/**`)
- **Write rules**: declarative validation (who can write where, field checks, state lookups)
- **Snapshot transforms**: field redaction before delivery (e.g. strip password hashes)
- **Snapshot visibility**: owner-only paths, friendship checks, public sub-paths, paths hidden while a named state is set (`unless_set`)
- **Rate limits**: login/register attempt throttling

Pass the app config with `--app-config`. Without it the relay uses the one `*.json`
file in `/etc/clasp`, or else `./config`, if that folder holds exactly one, as 4.5
did, and logs a warning: finding it is deprecated. The Docker image passes
`--app-config /etc/clasp/chat.json`.

### Writing a config

See [`config/chat.json`](config/chat.json) for a complete example (the CLASP Chat app config). The schema supports these check types in write rules:

- `state_field_equals_session`: state lookup field must match session identity
- `state_not_null`: state must exist at a path
- `state_null`: nothing (or null) may be stored at a path
- `value_field_equals_session`: written value field must match session identity
- `segment_equals_session`: path segment must match session identity
- `segment_not_state_field`: path segment must not equal a field of the map stored at a path
- `either_state_not_null`: at least one of two state paths must exist
- `require_value_field`: written value must contain a field
- `reject_unless_path_matches`: reject writes not matching a sub-pattern

## Development

The production `Dockerfile` builds from published crates on crates.io. For local development, build directly with Cargo:

```bash
cd deploy/relay
cargo run --features full -- --auth-port 7350 --app-config config/chat.json
```

## Connecting

### JavaScript

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const client = await new ClaspBuilder('wss://relay.clasp.to')
  .name('My App')
  .connect();

client.set('/hello', 'world');
client.on('/hello', (value) => console.log(value));
```

### Rust

```rust
use clasp_client::Clasp;

let client = Clasp::connect_to("wss://relay.clasp.to").await?;
client.set("/hello", "world").await?;
client.subscribe("/hello", |value, _| println!("{:?}", value)).await?;
```

### Embedded (ESP32)

```rust
use clasp_embedded::{Client, Value};

let mut client = Client::new();
let frame = client.prepare_set("/sensor/temp", Value::Float(25.5));
websocket.send(frame);
```

## Monitoring

### Health Check

Start the relay with `--health-port 7360`:

- `GET /healthz`: 200 while the process runs
- `GET /readyz`: 200 while it accepts clients, 503 before that and during shutdown

Both listen on 127.0.0.1 unless `--health-host` says otherwise. The WebSocket
port also answers a plain HTTP request with 200, with `--ws-tls` too, but an
HTTPS probe of a `--ws-tls` port gets an empty reply: use the health port.

Backups, alerts, upgrades and rollback are in
[Operations](../../docs/deployment/operations.md).

### Logs

```bash
docker logs clasp-relay -f
doctl apps logs <app-id> --follow
```

## Troubleshooting

### "Connection refused"

1. Check the relay is running: `docker ps`
2. Check the port is exposed: `docker port clasp-relay`
3. Check firewall rules

### "Upgrade failed"

WebSocket requires HTTP Upgrade header. Ensure your client uses `ws://` or `wss://`.

### Build fails on DigitalOcean

1. Check `source_dir` in app.yaml points to `deploy/relay`
2. Ensure Cargo.toml exists in deploy/relay/
3. Check build logs: `doctl apps logs <app-id> --type build`
