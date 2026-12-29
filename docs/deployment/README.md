---
title: Deployment
description: From local development to production deployment
order: 1
---

# Deployment

The CLASP server is the relay, `clasp-relay`: a standalone Rust binary in `deploy/relay/`. Run with no flags it is a zero-configuration WebSocket router for local development; flags and Cargo features add authentication, persistence, federation, clustering, embedded protocol servers and a rules engine. This section covers it from running locally to deploying in the cloud.

The `clasp server` command in the `clasp` CLI is not a router. It is a debug listener that prints what clients send it and routes nothing between them.

## Feature Flags

The relay uses Cargo feature flags to enable optional subsystems. Only compile what you need, or use `full` for everything. The relay ignores a 4.5 flag that needs a feature it was built without (`--journal`, `--mqtt-port`, `--metrics-port` and others), as 4.5 did, and logs a warning that names the feature. The cluster flags (`--nats-url`, `--redis-url`, `--state-backend defra` or `kv`), `--journal-backend defra` and `--token-signing-key` stop the relay at startup instead.

| Feature          | Description                                                   |
| ---------------- | ------------------------------------------------------------- |
| `quic`           | QUIC transport                                                |
| `mqtt-server`    | Embedded MQTT server                                          |
| `osc-server`     | Embedded OSC server                                           |
| `journal`        | SQLite event journal for full signal history                  |
| `defra`          | DefraDB journal backend                                       |
| `caps`           | Capability token delegation and validation, signed tokens     |
| `registry`       | Entity registry with persistent identity                      |
| `rules`          | JSON rules engine for server-side automation                  |
| `lens`           | LensVM WASM signal transforms                                 |
| `federation`     | Inter-relay federation via hub-and-spoke                      |
| `metrics`        | Prometheus metrics endpoint                                   |
| `nats`           | NATS signal bus for running several relays as one cluster     |
| `defra-state`    | Durable parameter state in DefraDB, shared by a cluster       |
| `presence-redis` | Redis session presence: a 404 for a P2P signal to a session on a crashed pod (P2P crosses pods over NATS without it) |
| `full`           | All of the above                                              |

Build with specific features:

```bash
cargo build --release --features journal,rules
```

Or everything:

```bash
cargo build --release --features full
```

The default build includes `websocket` and `rendezvous` support. The relay needs Rust 1.89 or later (its SQLite library, rusqlite 0.44), and 1.95 with the `bridges` feature, which `full` includes (the BACnet bridge's crates).

## Guides

- [Local Development](local-dev.md): a quick local router, Docker Compose, quick iteration
- [Relay Server](relay.md): what the relay is, how to configure it
- [Docker Deployment](docker.md): building and running containers
- [Cloud Deployment](cloud.md): DigitalOcean walkthrough
- [DigitalOcean 1-Click Deploy](digitalocean-marketplace.md): the Marketplace image and `clasp-setup`
- [Capacity and Sizing](capacity.md): clients and messages per server size, measured
- [Scaling and Tuning](scaling.md): host limits and backpressure for many connections
- [Running a Cluster](cluster.md): several relays acting as one over NATS
- [Production Checklist](production-checklist.md): TLS, auth, persistence, monitoring
- [Operations](operations.md): backups, health checks, alerts, upgrades and rollback

## Next Steps

Start with [Local Development](local-dev.md) to get a router running in seconds, or jump to [Relay Server](relay.md) if you are ready to configure a production deployment.
