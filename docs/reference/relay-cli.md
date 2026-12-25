---
title: Relay CLI Reference
description: Complete clasp-relay command-line reference
order: 2
---

# Relay CLI Reference

Complete reference for the `clasp-relay` binary. All flags, defaults, and environment variables.

The relay is a standalone binary (not part of the Cargo workspace) located in `deploy/relay/`. It can also be used as a library crate (`clasp-relay`) for embedding into other Rust applications: see `RelayConfig` in the source for the programmatic API.

## Usage

```
clasp-relay [OPTIONS]
```

## Core

| Flag | Default | Description |
|------|---------|-------------|
| `-p`, `--ws-port` (alias: `--port`) | `7330` | WebSocket listen port |
| `--host` | `0.0.0.0` | Listen host address |
| `-n`, `--name` | `CLASP Relay` | Server name (shown in WELCOME message) |
| `-v`, `--verbose` | off | Enable verbose logging |
| `--max-sessions` | `1000` | Maximum concurrent clients (0 = unlimited). A WebSocket or QUIC connection counts from accept to close, its handshake included; MQTT and OSC sessions count too |
| `--max-queued-bytes` | `1048576` | Bytes of droppable messages (params, events, streams) queued for one WebSocket client before its drop policy applies (at least 65536). Raise it for a client that takes bursts from many publishers; see [Capacity and Sizing](../deployment/capacity.md#when-one-subscriber-takes-a-lot) |
| `--max-queued-messages` | `256` | Messages queued for one WebSocket client before its drop policy applies, whatever their size (at least 16). Small messages reach this long before `--max-queued-bytes`: a client that takes bursts of events needs both raised |
| `--max-subscriptions` | `1000` | Maximum subscriptions per client (0 = unlimited). Past it, SUBSCRIBE gets ERROR 429. An MQTT connection is held to the same number of topic filters (SUBACK failure past it) |
| `--rate-limit` | `1000` | Operations per second a client may send on average (0 = no limit), with or without auth. A BUNDLE counts each message it carries; MQTT and OSC clients are held to it too. Past it, messages are dropped and the client gets one ERROR 429 (an MQTT PUBLISH is acknowledged and dropped, a SUBSCRIBE fails) |
| `--rate-burst` | `0` | Operations a client may send at once above `--rate-limit`. `0` means twice the rate |
| `--session-timeout` | `300` | Idle timeout in seconds (0 disables). A session with no traffic in either direction for this long is sent a CLASP PING, and on WebSocket also a WebSocket ping. If nothing comes back by the next sweep, it is closed with ERROR 502. WebSocket stacks answer the WebSocket ping by themselves, so older clients that ignore the CLASP PING stay connected. MQTT and OSC traffic counts as activity for their sessions. |
| `--no-websocket` | off | Disable WebSocket listener (use other protocols only) |

## Protocols

| Flag | Default | Description |
|------|---------|-------------|
| `--quic-port` | none | QUIC listen port (enables QUIC transport; requires `--cert`, `--key` and `--features quic`) |
| `--mqtt-port` | none | MQTT listen port (enables MQTT server adapter; requires `--features mqtt-server`). When the relay requires tokens, MQTT clients send a token as the password and are held to its scopes. With `--mqtt-tls` MQTT is served over TLS only; an authenticated relay without it warns unless given `--allow-plaintext-mqtt`. |
| `--mqtt-tls` | off | Serve MQTT over TLS (MQTTS) with `--cert` and `--key`. Without it MQTT is plaintext, as in 4.5, where the certificate was for QUIC only |
| `--mqtt-namespace` | `/mqtt` | MQTT namespace prefix for CLASP address mapping |
| `--osc-port` | none | OSC listen port (enables OSC server adapter; requires `--features osc-server`). OSC has no authentication: anyone who can reach the port can read and write the OSC namespace, so an authenticated relay warns unless given `--allow-unauthenticated-osc`. |
| `--osc-namespace` | `/osc` | OSC namespace prefix for CLASP address mapping |
| `--cert` | none | TLS certificate file (PEM format, for QUIC, `--mqtt-tls` and `--ws-tls`): the certificate, then any intermediates. |
| `--key` | none | TLS private key file (PEM format, for QUIC, `--mqtt-tls` and `--ws-tls`) |
| `--ws-tls` | off | Serve WebSocket over TLS (`wss://`) on `--ws-port` with `--cert` and `--key`, without a reverse proxy. TLS 1.2 and 1.3 (rustls, aws-lc-rs), session tickets on. A plain HTTP request to the port (a load balancer's probe) is still answered with 200. The relay checks the files once a minute and serves a renewed certificate to new connections without a restart; a renewal that does not load (a key that does not match) is logged and the old certificate kept. |
| `--allow-plaintext-mqtt` | off | Let an authenticated relay serve MQTT without TLS. Clients send their token as the password, so it crosses the network in the clear. |
| `--allow-unauthenticated-osc` | off | Let an authenticated relay serve OSC, which has no authentication. |
| `--allow-anonymous-mqtt` | off | On an authenticated relay, let MQTT clients that give no password connect, with `read:` and `write:` on the MQTT namespace (as 4.5 let every MQTT client in). A password is still checked as a token. Needs `--mqtt-port`. |
| `--mqtt-anonymous-scopes` | none | The scopes of MQTT clients that give no password, comma separated (`read:/mqtt/sensors/**,write:/mqtt/sensors/**`). Implies `--allow-anonymous-mqtt`. A scope that does not parse stops the relay. |

## TTL

| Flag | Default | Description |
|------|---------|-------------|
| `--param-ttl` | `3600` | Parameter TTL in seconds (0 = disabled). Parameters not updated within this time are automatically removed. With `--state-backend kv` it is also the TTL of a value in the buckets, counted from its last write. |
| `--signal-ttl` | `3600` | Signal TTL in seconds (0 = disabled). Signal definitions not accessed within this time are automatically removed. |
| `--no-ttl` | off | Disable all TTL expiration (parameters and signals persist indefinitely) |

## Auth

| Flag | Default | Description |
|------|---------|-------------|
| `--auth-port` | none | Auth HTTP server port (enables authentication subsystem) |
| `--auth-db` | `relay-auth.db` | Auth database path (SQLite). Holds user accounts; tokens are kept in memory. |
| `--cors-origin` | unset (any origin) | Allowed CORS origin(s) for the auth API (comma-separated). If not set, or if one of them is `*`, CORS is permissive (development only) and the relay logs a warning. |
| `--no-guest` | off | Turn off `/auth/guest`. |
| `--no-register` | off | Turn off `/auth/register`; existing users can still log in. |
| `--trusted-proxy` | none | Address or CIDR block of a reverse proxy in front of the auth port (repeatable). The auth rate limits then count the client named in `X-Forwarded-For` (the rightmost address that is not a trusted proxy) instead of the proxy. Without it the header is ignored. IPv6 clients are counted per /64. |
| `--admin-port` | none | Port of the admin API: `/auth/revoke`, the entity registry (`/api/entities`) and journal queries (`/api/journal/*`, at most 1000 entries a request). Needs `--auth-port`. Without it these APIs are not served; they are never served on the auth port. |
| `--admin-host` | `127.0.0.1` | Address the admin API listens on. |
| `--admin-token` | none | Admin token file path. If the file exists, reads the token from it. If not, generates a new admin token and writes it to the file. The token is registered with `admin:/**` scope (no expiry). With a file that does not hold a `cpsk_` token, the relay runs without an admin token and logs a warning (4.5 loaded such a file and never accepted it). |
| `--token-ttl` | `86400` | Lifetime in seconds of the tokens the auth endpoints issue, and the default for other CPSK tokens registered without an expiry. With `--auth-port`, `0` is read as a year, with a warning (4.5: no expiry); give a lifetime. |
| `--token-audience` | none | The deployment name written into the signed tokens this relay issues (`--token-signing-key`) and required in the signed and entity tokens it accepts. |
| `--entity-token-max-age` | `2592000` | Oldest entity token accepted, in seconds since it was minted (30 days). |
| `--token-recheck` | `15` | How often, in seconds, every connected session's token is validated again (0 = never). A session whose token now grants different scopes is closed; one whose token was revoked is closed after two checks in a row fail. |

## Persistence

| Flag | Default | Description |
|------|---------|-------------|
| `--persist` | none | Path to state snapshot file (enables persistence across restarts). A file that does not parse is renamed to `<file>.corrupt-<seconds>` and the relay starts empty; one that cannot be read stops the relay |
| `--persist-interval` | `30` | Snapshot interval in seconds. With `--persist`, `0` is read as 30, with a warning. |

## Local network

| Flag | Default | Description |
|------|---------|-------------|
| `--announce` | off | Announce the relay over mDNS as `_clasp._tcp.local`, under `--name` and the WebSocket port, so apps that browse for it (such as those using `clasp-discovery`) find it without an address. Needs the `announce` feature (off by default, and not in `full`); without it the relay stops at startup. |

## Rendezvous

| Flag | Default | Description |
|------|---------|-------------|
| `--rendezvous-port` | `0` | Rendezvous server port for WAN discovery (serves `/api/v1/*`). Off (0) unless set; 7340 by convention. |
| `--rendezvous-ttl` | `300` | Rendezvous TTL in seconds (how long device registrations last) |

Only a device's registrant can unregister or refresh it: registering returns a `secret`, sent back as `Authorization: Bearer <secret>` (the Rust `RendezvousClient` does this for the devices it registered). With `--auth-port`, registering and discovering also need a token the relay accepts, in the same header. A registration body is at most 4 KB; one source address (an IPv6 /64) can hold 10 registrations (429 past that) and the server 10,000 (503 when full; nothing is evicted).

## Journal

Requires: `--features journal`

| Flag | Default | Description |
|------|---------|-------------|
| `--journal` | none | SQLite journal path for state persistence and replay |
| `--journal-memory` | off | Keep the journal in memory (an in-memory SQLite database), lost on restart |
| `--journal-backend` | `sqlite` | `sqlite` or `defra`. `defra` requires `--features defra` and still needs `--journal <PATH>` to turn the journal on (the path is not used). |
| `--defra-url` | none | DefraDB GraphQL endpoint for `--journal-backend defra` and `--state-backend defra`. Without it the relay uses `http://localhost:9181`. |
| `--journal-max-entries` | `1000000` with `--journal`, `100000` with `--journal-memory` | Most entries the journal keeps; `0` for no limit. Checked every 5 seconds: past it, the current params are saved as the journal's snapshot (so a restart still restores them) and the oldest entries are removed. REPLAY and `/api/journal/*` no longer return those. Not applied to the `defra` backend. |

## State

| Flag | Default | Description |
|------|---------|-------------|
| `--max-params` | `100000` | Most params held; `0` for no limit. Past it, a param is evicted from the namespace (first address segment) holding the most bytes, least recently used first. Applies with `--no-ttl` too. |
| `--welcome-snapshot` | `empty` with `--nats-url`, else `full` | What a new session is sent after WELCOME: `full` (every param it may read) or `empty` (params come through its subscriptions). See [Late joiners](../deployment/cluster.md#late-joiners). |
| `--max-state-bytes` | `256M` | Most bytes the params hold, as an estimate of their memory; `0` for no limit. A number of bytes or a size with a `K`, `M` or `G` suffix. Eviction as for `--max-params`; a single value larger than this is refused. |
| `--state-backend` | `memory` | Parameter state backend: `memory`, `defra` or `kv`. `defra` stores parameter state durably in DefraDB at `--defra-url` (`http://localhost:9181` without it), so every relay pointed at the same DefraDB shares one parameter store. Requires `--features defra-state`. `kv` keeps it in NATS JetStream key-value buckets shared by the cluster; needs `--nats-url` and NATS 2.11+, and is refused with `--persist`, since the buckets already outlive every relay. See [Parameters in NATS](../deployment/cluster.md#parameters-in-nats). |
| `--kv-replicas` | `1` | Replicas of each parameter bucket with `--state-backend kv`. Use 3 on a three-server NATS cluster. It applies to buckets the relay creates; a bucket that exists keeps its settings, and the relay logs a warning if its replicas differ. |
| `--strict-params` | none | With `--state-backend kv`, an address pattern whose writes are decided in the parameter buckets, so expected revisions and locks hold across every relay; such a write is refused with ERROR 501 while NATS does not answer. Repeat for more patterns; give every relay the same ones. See [Strict params](../deployment/cluster.md#strict-params). |
| `--strict-lock-lease` | `30` | Seconds a lock on a `--strict-params` address outlives a relay that dies or loses NATS while one of its clients holds it. The holder's relay renews it every third of this. |
| `--param-cache-keep` | `30` | With `--state-backend kv`, seconds a parameter no subscriber on this relay needs stays in its memory after it was last set or read in from the buckets (0 keeps every parameter). The buckets hold it; a later subscriber or GET reads it back. See [Parameters in NATS](../deployment/cluster.md#parameters-in-nats). |

## Cluster

Requires: `--features nats` for the `--nats-*` flags. `--pod-id` works in every build.

| Flag | Env | Default | Description |
|------|-----|---------|-------------|
| `--pod-id` | `POD_ID` | generated | Name of this relay process in a cluster. A random 8 character boot suffix is always appended (`relay-0` runs as `relay-0-3fa9c1d2`), so a restarted pod never reuses the id of its previous incarnation. Peers key signal-bus loop prevention and duplicate suppression on the pod id, and presence fencing keys session ownership on it; a reused id would make them mistake the new process for the old one and drop its signals. Without the flag the id is `relay-<16 random hex characters>`. |
| `--nats-url` | `NATS_URL` | none | NATS server URL, for example `nats://nats:4222`, or several separated by commas (`nats://n1:4222,nats://n2:4222`). Enables the cross-pod signal bus. At startup the relay keeps trying for 60 seconds, then exits if it cannot connect. |
| `--nats-user` | `NATS_USER` | none | NATS username. Requires `--nats-password`. |
| `--nats-password` | `NATS_PASSWORD` | none | NATS password. Requires `--nats-user`. |
| `--nats-token` | `NATS_TOKEN` | none | NATS auth token. |
| `--nats-creds` | `NATS_CREDS` | none | Path to a NATS credentials file (`.creds`, JWT and NKey seed). |
| `--nats-tls-ca` | none | none | PEM file with the CA certificate(s) that signed the NATS server certificate. |
| `--nats-require-tls` | none | off | Refuse to talk to NATS without TLS. |
| `--nats-max-event-age` | none | `5` | While the pod's NATS connection is down, how many seconds an event (or a timeline, or a gesture's end) may wait to be sent once it is back; older ones are dropped. Params are sent as the latest value per address, stream and gesture samples are dropped. 1 to 3600. See [NATS outages](../deployment/cluster.md#nats-outages). |
| `--max-bus-subjects` | none | `0` | Most distinct NATS subjects this pod subscribes to for its clients (0 = unlimited). Each distinct subscription pattern costs one or two. Past the limit, a SUBSCRIBE to a pattern no client on the pod holds yet gets ERROR 429; patterns already held still work. |
| `--no-bus-state-sync` | none | off | Do not fetch parameter values from other pods when this pod starts to need a NATS subject. Without the fetch, a client subscribing on this pod gets only values written while some client here was subscribed. The fetch is always off with `--state-backend defra` or `kv`. See [Late joiners](../deployment/cluster.md#late-joiners). |

Choose at most one of user and password, token, or credentials file. Giving any `--nats-*` option without `--nats-url` is an error. Command-line arguments are visible in `ps`, so pass secrets through the environment variables; a flag wins over its variable when both are set.

The bus is trusted: a relay delivers what arrives on it without checking scopes or write rules again. NATS must be reachable by relay pods only, never by clients.

Combining `--persist` with `--nats-url` logs a warning: each pod restores its own local snapshot, so pods can start with different values for the same address.

Known limits of a cluster: with `--state-backend memory`, a pod holds the parameters written while its clients were subscribed, plus those it fetches from other pods when it starts to need a subject, so a GET without a subscription can miss a value held elsewhere; `on_interval` rule actions stay on each pod; sessions do not resume across reconnects, though a resumable subscription gets the logged events it missed (see [Event replay](#event-replay)). See [Running a Cluster](../deployment/cluster.md).

## Event replay

Works in every build. With `--nats-url` the log is a JetStream stream shared by all relays; without it the log is in memory on this relay and lost on restart. See [Event Replay](../core/replay.md).

| Flag | Env | Default | Description |
|------|-----|---------|-------------|
| `--replay-pattern` | none | none | Address pattern whose Events are logged, repeatable (for example `/chat/**`). Without it there is no event log and resumable subscriptions behave as plain ones. |
| `--replay-max-age` | none | `600` | Oldest logged event kept, in seconds. |
| `--replay-max-bytes` | none | `64M` | Most bytes of logged events kept: a number of bytes or a size with a K, M or G suffix (powers of 1024). |
| `--replay-stream` | none | `CLASP_EVENTS` | JetStream stream that holds the log. Needs `--nats-url`. |
| `--replay-replicas` | none | `1` | Replicas of the JetStream stream, at least 1. Needs `--nats-url`. |

`--replay-stream` and `--replay-replicas` without `--replay-pattern` or without `--nats-url` are errors, as are an invalid pattern and an age or size of zero. Start every relay in a cluster with the same patterns. The relay logs `Event log: JetStream stream CLASP_EVENTS for ...` or `Event log: in memory (single relay) for ...` at startup.

## Presence

Requires: `--features presence-redis` (it includes `nats`) and `--nats-url`.

| Flag | Env | Default | Description |
|------|-----|---------|-------------|
| `--redis-url` | `REDIS_URL` | none | Redis URL, for example `redis://redis:6379`. Records which pod each session is connected to. P2P signals cross pods without it (the session id names its pod); with it, a signal for a session on a crashed pod gets 404 instead of being lost. A URL can carry a password, so prefer the environment variable; the URL is redacted in logs. |
| `--presence-ttl` | none | `30` | Seconds a presence entry lives without a heartbeat. After a pod dies, its sessions are unreachable for at most this long, then a signal to them gets a 404. |
| `--presence-heartbeat` | none | `15` | Seconds between heartbeats. Must be above zero and below `--presence-ttl`. |

`--redis-url` without `--nats-url` is an error: the signal travels over the bus. Redis 6.2 or later and Valkey both work.

## Capabilities

Requires: `--features caps`

| Flag | Default | Description |
|------|---------|-------------|
| `--trust-anchor` | none | Trust anchor key file for [capability tokens](../auth/capability-tokens.md): the root public key as 32 raw bytes (see [Generate Keys](../auth/capability-tokens.md#generate-keys)), or the root signing key file (64 hex characters), which logs a warning because a relay does not need the private key. Repeatable, one anchor per flag. Needs `--auth-port`. |
| `--cap-max-depth` | `5` | Maximum delegation chain depth for capability tokens |
| `--token-signing-key` | none | Ed25519 signing key file (64 hex characters, from `clasp key generate --out`). The auth endpoints then issue signed `rtk_` tokens instead of CPSK tokens, and every relay started with the same key accepts them. Needs `--auth-port`. See [Signed tokens](../auth/cpsk.md#signed-tokens-for-a-cluster). |
| `--token-verify-key` | none | Extra key file whose signed tokens are accepted, for key rotation: a signing key file or a 32-byte public key. Repeatable. Needs `--token-signing-key`. |

## Registry

Requires: `--features registry`

| Flag | Default | Description |
|------|---------|-------------|
| `--registry-db` | none | SQLite database path for the entity registry |

## Rules

Requires: `--features rules`

| Flag | Default | Description |
|------|---------|-------------|
| `--rules` | none | JSON file containing rule definitions, in the format of the [Rules Schema](rules-schema.md). When two rules share an id, the later one is used and the relay logs a warning (deprecated). |

## Lenses

Requires: `--features lens`

| Flag | Default | Description |
|------|---------|-------------|
| `--lenses` | none | JSON file of WASM lens transform mappings, for example `[{"address": "/sensors/*/temp", "wasm": "/path/to/calibrate.wasm", "params": {"offset": 0.3}}]`. The module gets the value itself and keeps nothing between values; the example lenses in `lenses/` do not work here ([Authoring Lenses](../transforms/authoring-lenses.md)) |

A lens transforms the value of every write to a matching address before it is stored: a SET, a SET inside a BUNDLE, an MQTT PUBLISH and an OSC message. Write rules from the app config see the value as sent. Events (PUBLISH) are not transformed.

## App Config

| Flag | Default | Description |
|------|---------|-------------|
| `--app-config` | none | JSON file defining scopes, write rules, and snapshot rules. Without it the relay uses the one `*.json` in `/etc/clasp`, or else `./config`, if that folder holds exactly one, with a deprecation warning. See [App Config Schema](app-config-schema.md). |

## Federation

Requires: `--features federation`

| Flag | Default | Description |
|------|---------|-------------|
| `--federation-hub` | none | Hub WebSocket URL for federation leaf mode (e.g., `ws://hub:7330`) |
| `--federation-id` | none | Local router identity for federation |
| `--federation-namespace` | none | Namespace pattern(s) owned by this router. Repeatable: specify multiple times for multiple namespaces. |
| `--federation-token` | none | Auth token to present to the federation hub |

## Metrics

Requires: `--features metrics`

| Flag | Default | Description |
|------|---------|-------------|
| `--metrics-port` | none | Prometheus metrics HTTP port (enables `/metrics` endpoint). The names are in [Metrics](metrics.md). |
| `--metrics-host` | `127.0.0.1` | Address `/metrics` listens on. |

## Health

| Flag | Default | Description |
|------|---------|-------------|
| `--health-port` | none | Health check HTTP port (enables `/healthz` and `/readyz` endpoints) |
| `--health-host` | `127.0.0.1` | Address `/healthz` and `/readyz` listen on. A probe from outside the relay's host or container (a reverse proxy in another container, a Kubernetes kubelet) needs `0.0.0.0`. |

Every HTTP listener of the relay (auth, admin, health, metrics, rendezvous) serves one HTTP/1 request per connection, closes a connection whose request headers have not arrived 10 seconds after it opened, and answers 408 to a request still running after 30 seconds.

## Console

Requires: `--features console` (in the default features and `full`). See [Console](../deployment/console.md).

| Flag | Default | Description |
|------|---------|-------------|
| `--console` | off | Serve the CLASP Console, a web UI for this relay |
| `--console-bind` | `127.0.0.1:7380` | Where the console listens. A bind beyond loopback needs `--console-insecure` |
| `--console-data` | `relay-console` | The console's people, audit log and setup token |
| `--console-admin-password-file` | none | Make the first admin from the password in this file instead of a one-time setup link |
| `--console-admin-name` | `admin` | Name of the first admin |
| `--console-insecure` | off | Allow a console bind beyond loopback over plain HTTP |
| `--console-allowed-host` | none | Another host name the console answers to, such as a TLS proxy's (repeatable) |
| `--console-secure-cookies` | off | Mark the console's cookie Secure, behind a TLS proxy |
| `--console-trust-proxy` | off | Behind a reverse proxy on this machine: take the client's address from the last `X-Forwarded-For` entry of requests from loopback, for sign-in limits and the audit log |
| `--console-reset-password` | none | Set the named person's console password from a line on stdin, then exit |

## Shutdown

| Flag | Default | Description |
|------|---------|-------------|
| `--drain-timeout` | `30` | Graceful shutdown drain timeout in seconds. On SIGTERM or SIGINT the relay reports not ready, stops accepting, closes every session and exits as soon as they are gone. This is the upper bound on that wait, not a fixed delay. |

## Environment Variables

| Variable | Description |
|----------|-------------|
| `RUST_LOG` | Log level filter (e.g., `info`, `debug`, `clasp_router=trace`). Uses the standard `tracing-subscriber` `EnvFilter` syntax. |
| `LOG_FORMAT` | Set to `json` for structured JSON log output. |
| `POD_ID` | Same as `--pod-id`. |
| `NATS_URL` | Same as `--nats-url`. |
| `NATS_USER`, `NATS_PASSWORD` | Same as `--nats-user` and `--nats-password`. |
| `NATS_TOKEN` | Same as `--nats-token`. |
| `NATS_CREDS` | Same as `--nats-creds`. |
| `REDIS_URL` | Same as `--redis-url`. |

## Feature Flags

Compile-time features for `cargo build --features <flag>`, run in `deploy/relay`. The default features are `websocket`, `rendezvous` and `console`. These flags are ignored, with a warning that names the feature, when the binary was built without it, as 4.5 ignored them: `--quic-port`, `--mqtt-port`, `--osc-port`, `--rendezvous-port`, `--journal` and `--journal-memory`, `--trust-anchor`, `--registry-db`, `--rules`, `--lenses`, `--federation-hub` and `--metrics-port`. `--nats-url`, `--redis-url`, `--token-signing-key`, `--state-backend defra`, `--journal-backend defra`, `--console` and `--announce` without their feature stop the relay at startup.

| Feature | Description |
|---------|-------------|
| `quic` | QUIC transport (`--quic-port`) |
| `mqtt-server` | Embedded MQTT server (`--mqtt-port`) |
| `osc-server` | Embedded OSC server (`--osc-port`) |
| `journal` | SQLite-backed state journal with replay support |
| `defra` | DefraDB journal backend (`--journal-backend defra`); includes `journal` |
| `caps` | Ed25519 capability token validation and signed `rtk_` tokens |
| `registry` | Entity registry with SQLite storage |
| `rules` | JSON-based rules engine for declarative automation |
| `lens` | LensVM WASM transforms (`--lenses`) |
| `federation` | Router-to-router federation (hub/leaf topology) |
| `metrics` | Prometheus exporter (`--metrics-port`) |
| `nats` | NATS signal bus for a cluster of relays (`--nats-url`) |
| `defra-state` | DefraDB parameter state backend (`--state-backend defra`) |
| `console` | The CLASP Console web UI (`--console`) |
| `presence-redis` | Redis session presence (`--redis-url`): 404 for P2P signals to sessions on a crashed pod; includes `nats` |
| `full` | All of the above |
| `announce` | mDNS announcement on the local network (`--announce`), for desktop builds such as the one the CLASP Bridge bundles; not in `full` |

Building the relay needs Rust 1.89 or later.

## Examples

Features are chosen when the binary is built, not on the `clasp-relay` command line. Each example assumes a binary built with the features it uses, for example `cargo build --release --features full`.

**Minimal development server:**

```bash
clasp-relay
```

Starts WebSocket on `0.0.0.0:7330` with default TTLs and no auth.

**Production with auth and persistence:**

```bash
clasp-relay \
  --ws-port 7330 \
  --auth-port 7331 \
  --app-config /etc/clasp/app.json \
  --admin-token /etc/clasp/admin.token \
  --persist /var/lib/clasp/state.snapshot \
  --persist-interval 60 \
  --cors-origin "https://app.example.com"
```

Give `--auth-port` an app config with `scopes` templates. With `--auth-port` and no app config, guest and registered tokens grant `read:/**` and `write:/**`, as in 4.5, with a warning at startup, unless `--no-guest` and `--no-register` turn both of those endpoints off. A token issued without scope templates (a login, with both off) grants nothing.

**Multi-protocol with QUIC and MQTT** (features `quic` and `mqtt-server`):

```bash
clasp-relay \
  --ws-port 7330 \
  --quic-port 7332 \
  --mqtt-port 1883 \
  --cert /etc/clasp/cert.pem \
  --key /etc/clasp/key.pem
```

**With app config and journal** (feature `journal`):

```bash
clasp-relay \
  --ws-port 7330 \
  --auth-port 7331 \
  --app-config ./config/chat.json \
  --journal /var/lib/clasp/journal.db
```

**Federation leaf node** (feature `federation`):

```bash
clasp-relay \
  --ws-port 7330 \
  --federation-hub ws://hub.example.com:7330 \
  --federation-id "edge-01" \
  --federation-namespace "/lights/**" \
  --federation-namespace "/sensors/**" \
  --federation-token "$FED_TOKEN"
```

Rendezvous is off unless `--rendezvous-port` is set; 7340 is its usual port, so do not give that to `--ws-port` as well.

**Full production deployment** (feature `full`):

```bash
clasp-relay \
  --ws-port 7330 \
  --auth-port 7331 \
  --health-port 7332 \
  --metrics-port 9090 \
  --admin-token /etc/clasp/admin.token \
  --app-config /etc/clasp/app.json \
  --persist /var/lib/clasp/state.snapshot \
  --journal /var/lib/clasp/journal.db \
  --trust-anchor /etc/clasp/root.pub \
  --cors-origin "https://app.example.com" \
  --drain-timeout 60 \
  --max-sessions 5000
```

**Cluster pod** (feature `full`, or `nats`, `presence-redis` and `caps`):

```bash
NATS_URL=nats://nats.internal:4222 NATS_USER=relay NATS_PASSWORD=... \
REDIS_URL=redis://redis.internal:6379 \
clasp-relay \
  --pod-id "$HOSTNAME" \
  --auth-port 7331 \
  --app-config /etc/clasp/app.json \
  --token-signing-key /etc/clasp/token.key \
  --replay-pattern '/chat/**' \
  --health-port 7332 --health-host 0.0.0.0
```

See [Running a Cluster](../deployment/cluster.md).
