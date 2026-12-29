---
title: Relay Server
description: The CLASP relay, production server with auth, persistence, and federation
order: 3
---

# Relay Server

The relay server (`clasp-relay`) is CLASP's production deployment target. It wraps a CLASP router with authentication, persistence, federation, clustering, a rules engine, and embedded protocol servers. It is a standalone Rust binary located in `deploy/relay/`, separate from the main workspace.

## Architecture

```
Clients (WS/QUIC) ──┐
MQTT Clients ────────┤
OSC Clients ─────────┼── clasp-relay ── Router ── State Store
HTTP Auth ───────────┤                          ── Journal
Federation Peers ────┘                          ── Rules Engine
```

The relay accepts connections over WebSocket, QUIC, MQTT, and OSC. All protocol traffic is normalized into CLASP signals and routed through the same state store. Auth is handled by a separate HTTP server on its own port.

## Quick Start

With Docker:

```bash
docker run -p 7330:7330 clasp-relay
```

From source:

```bash
cd deploy/relay
cargo run --release --features full
```

Both start a relay with WebSocket on port 7330, no auth and no persistence. The Docker image's default command also serves health checks on 7360 and loads the chat app config (`--app-config /etc/clasp/chat.json`). The `deploy/relay` image is built from the crates published on crates.io (see [Docker Deployment](docker.md)); build from source to run changes that are not published yet. The relay needs Rust 1.89 or later.

## Core Configuration

| Flag                | Default       | Description                                |
| ------------------- | ------------- | ------------------------------------------ |
| `--ws-port`         | `7330`        | WebSocket listener port                    |
| `--host`            | `0.0.0.0`    | Bind address                               |
| `--name`            | `CLASP Relay` | Human-readable relay name (sent in WELCOME) |
| `--max-sessions`    | `1000`        | Maximum concurrent client sessions         |
| `--session-timeout` | `300`         | Idle timeout in seconds (0 disables). An idle session is sent a PING and closed with ERROR 502 if nothing comes back by the next sweep. |
| `--verbose`         |               | Enable verbose logging                     |
| `--no-websocket`    |               | Disable the WebSocket listener             |
| `--announce`        |               | Announce the relay on the local network over mDNS, so desktop apps such as the CLASP Bridge find it. Needs a relay built with the `announce` feature (off by default). |

## Multi-Protocol

The relay can serve MQTT, OSC, and QUIC clients alongside WebSocket. Each protocol server maps its native addressing into the CLASP namespace. The relay must be built with the matching features (`mqtt-server`, `osc-server`, `quic`, or `full`); without them it ignores the flag and logs a warning that names the missing feature.

```bash
clasp-relay \
  --mqtt-port 1883 \
  --osc-port 8000 \
  --quic-port 7331 --cert cert.pem --key key.pem
```

MQTT clients publishing to `sensors/temp` appear as `/mqtt/sensors/temp` for WebSocket subscribers. OSC messages sent to `/stage/dimmer` appear as `/osc/stage/dimmer`. The namespace prefix is configurable:

```bash
clasp-relay \
  --mqtt-port 1883 --mqtt-namespace /devices \
  --osc-port 8000 --osc-namespace /stage
```

When the relay requires tokens (`--auth-port`), MQTT clients must send a token as the MQTT password and are held to its scopes and to the app config's write rules; MQTT clients without a password are refused unless the relay is given `--allow-anonymous-mqtt` (read and write on the MQTT namespace) or `--mqtt-anonymous-scopes` (the scopes you list). A client that gives a password is still held to its token. With `--mqtt-tls` (and `--cert` and `--key`), MQTT is served over TLS only; without it, an authenticated relay logs a warning unless also given `--allow-plaintext-mqtt`, because the tokens cross the network in the clear. OSC has no authentication: anyone who can reach the OSC port can read and write the OSC namespace, so an authenticated relay logs a warning unless also given `--allow-unauthenticated-osc`.

QUIC requires TLS certificates via `--cert` and `--key`. For how each transport works and when to use it, see [Transports](../core/transports.md).

## TTL Configuration

Parameters and signal definitions have a default time-to-live of 1 hour (3600 seconds). A parameter not updated, or a signal definition not accessed, within its TTL is removed.

| Flag           | Default | Description                       |
| -------------- | ------- | --------------------------------- |
| `--param-ttl`  | `3600`  | TTL for parameter values (seconds)|
| `--signal-ttl` | `3600`  | TTL for signal definitions (seconds)|
| `--no-ttl`     |         | Disable TTL expiration entirely   |

## Feature Flags

Optional subsystems are compiled in via Cargo feature flags. Each flag unlocks additional CLI options.

| Feature      | What it enables                         | Required CLI options                      |
| ------------ | --------------------------------------- | ----------------------------------------- |
| `journal`    | SQLite event journal                    | `--journal <path>` or `--journal-memory`  |
| `caps`       | Capability token delegation             | `--trust-anchor <path>` (repeatable)      |
| `registry`   | Persistent entity registry              | `--registry-db <path>`                    |
| `rules`      | Rules engine (server-side automation)   | `--rules <path>`                          |
| `bridges`    | Protocol bridges run by the relay: OSC, Art-Net, sACN, DMX, MQTT, WebSocket, HTTP, Socket.IO ([Run by the Relay](../protocols/README.md#run-by-the-relay)) | `--bridges <path>`, or the console |
| `bridges-midi` | MIDI bridges too (ALSA on Linux; includes `bridges`) | as `bridges` |
| `federation` | Inter-relay federation                  | `--federation-hub`, `--federation-id`     |
| `nats`       | Cross-relay signal bus for a cluster    | `--nats-url`                              |
| `presence-redis` | Session presence in a cluster: a sender learns at once that a session on a crashed pod is gone (includes `nats`) | `--redis-url` |
| `defra-state` | Parameter state in DefraDB            | `--state-backend defra`                   |
| `full`       | All of the above but `bridges-midi`, plus `quic`, `mqtt-server`, `osc-server`, `metrics`, `lens` and `defra` | (any of the above) |

Build with specific features:

```bash
cargo build --release --features journal,rules
```

## Common Configurations

**Basic (no auth):**

```bash
clasp-relay
```

**With auth:**

```bash
clasp-relay \
  --auth-port 7350 \
  --auth-db ./data/auth.db \
  --app-config ./config/app.json \
  --cors-origin https://app.example.com \
  --admin-token ./secrets/admin.token
```

The app config's `scopes` templates decide what the issued tokens allow. With `--auth-port` and no app config, guest and registered tokens grant `read:/**` and `write:/**`, as in 4.5, and the relay logs a warning, unless `--no-guest` and `--no-register` turn both of those endpoints off. A token issued without scope templates (a login, with both off) grants nothing. See [App Config](../server/app-config.md).

**With auth and journal:**

```bash
clasp-relay \
  --auth-port 7350 \
  --auth-db ./data/auth.db \
  --app-config ./config/app.json \
  --cors-origin https://app.example.com \
  --admin-token ./secrets/admin.token \
  --journal ./data/journal.db \
  --persist ./data/state.json
```

**Full production setup:**

```bash
clasp-relay \
  --auth-port 7350 --auth-db ./data/auth.db \
  --trusted-proxy 127.0.0.1 \
  --cors-origin https://app.example.com \
  --admin-token ./secrets/admin.token \
  --journal ./data/journal.db \
  --persist ./data/state.json --persist-interval 30 \
  --app-config ./config/app.json \
  --mqtt-port 8883 --mqtt-tls --cert ./certs/cert.pem --key ./certs/key.pem \
  --param-ttl 3600 \
  --max-sessions 500 \
  --health-port 7360 \
  --metrics-port 9090
```

The `data` directory must exist. Without `--auth-db`, accounts go to `relay-auth.db` in the working directory, which in a container is lost with it unless that is the data volume. `--trusted-proxy` is the address of the reverse proxy that serves `wss://` and the auth API; here `--cert` and `--key` are for MQTT. To serve `wss://` from the relay itself, add `--ws-tls` (see [TLS Setup](../auth/tls.md)).

MQTT devices connect to this relay over TLS (`mqtts://`) and send a token as their MQTT password.

## Rendezvous

The relay includes a built-in rendezvous server for WAN discovery: an HTTP API under `/api/v1/` (`register`, `discover`, `refresh`, `unregister`, `health`) where devices register themselves and find each other.

| Flag                | Default | Description                              |
| ------------------- | ------- | ---------------------------------------- |
| `--rendezvous-port` | `0`     | HTTP rendezvous port; 0 (off) unless set, 7340 by convention |
| `--rendezvous-ttl`  | `300`   | Registration TTL in seconds              |

Rendezvous is off unless `--rendezvous-port` is set (before 5.0 it listened on 7340 by default). Only a device's registrant can unregister or refresh it: registering returns a `secret`, sent back as `Authorization: Bearer <secret>` (the Rust `RendezvousClient` does this for the devices it registered). With `--auth-port`, registering and discovering also need a token the relay accepts, in the same header. A registration body is at most 4 KB; one source address (an IPv6 /64) can hold 10 registrations (429 past that) and the server 10,000 (503 when full; nothing is evicted).

## Graceful Shutdown

The relay supports graceful shutdown with a configurable drain timeout:

```bash
clasp-relay --drain-timeout 30
```

On SIGTERM or SIGINT, the relay reports not ready on `/readyz`, stops accepting new connections, closes its sessions, and exits as soon as they are gone, waiting at most `--drain-timeout` seconds.

## Next Steps

- [Running a Cluster](cluster.md): several relays acting as one
- [Scaling and Tuning](scaling.md): host limits for many connections
- [Docker Deployment](docker.md): containerize the relay
- [Auth setup](../auth/README.md): configure authentication
- [Production Checklist](production-checklist.md): verify your deployment
- [Operations](operations.md): backups, monitoring, upgrades
