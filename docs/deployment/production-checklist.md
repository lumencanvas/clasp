---
title: Production Checklist
description: Checklist for production CLASP deployments
order: 6
---

# Production Checklist

Before going to production, verify each item on this checklist. Not everything is required: pick what applies to your use case. Items marked "Optional" are for specific feature sets.

## TLS

- [ ] TLS for WebSocket, one of: a reverse proxy or load balancer (Caddy, nginx), or the relay itself with `--ws-tls --cert cert.pem --key key.pem`. `--cert` and `--key` without `--ws-tls` leave the WebSocket port in plaintext: they then apply to QUIC, and to MQTT with `--mqtt-tls` (MQTT is then TLS only)
- [ ] The startup log says `WebSocket: wss://` if the relay is meant to serve TLS itself
- [ ] Load balancer probes go to `--health-port` over HTTP: an HTTPS probe of a `--ws-tls` port gets an empty reply
- [ ] Clients connect via `wss://` not `ws://`
- [ ] Certificate auto-renewal configured (Let's Encrypt via Caddy, certbot, or cloud provider)
- [ ] QUIC port uses the same certificate: `--quic-port 7331 --cert cert.pem --key key.pem`

## Authentication

- [ ] Auth HTTP server enabled: `--auth-port 7350`. Without it anyone who can reach the relay reads and writes everything
- [ ] Account database on persistent storage: `--auth-db /var/lib/clasp/auth.db`. Without the flag it is `relay-auth.db` in the working directory
- [ ] App config with `scopes` templates passed with `--app-config`, or `--no-guest --no-register` on a relay that only accepts capability, signed or entity tokens
- [ ] CORS restricted to your domain: `--cors-origin https://yourdomain.com`
- [ ] Admin token file set: `--admin-token /var/lib/clasp/admin.token`. The relay writes a new token there if the file is missing
- [ ] Admin token file has restricted permissions (`chmod 600`), owned by the relay's user (999 in the image). A token you write yourself starts with `cpsk_`; with a file that holds other text the relay runs without an admin token and logs a warning.
- [ ] Behind a reverse proxy: `--trusted-proxy <proxy address>`, so the auth rate limits count clients and not the proxy. Give the proxy a fixed address (the shipped compose files put Caddy on 172.29.0.10).
- [ ] Token TTL configured appropriately: `--token-ttl 86400`
- [ ] Token recheck interval chosen: `--token-recheck 15` (a revoked token is served for at most two intervals)
- [ ] Optional: capability tokens enabled: `--trust-anchor anchor.pub`
- [ ] Optional: cap delegation depth limited: `--cap-max-depth 5`
- [ ] Optional: entity registry enabled: `--registry-db ./registry.db`

## Persistence

- [ ] State snapshots enabled: `--persist /var/lib/clasp/state.json`
- [ ] Snapshot interval configured: `--persist-interval 30`
- [ ] Persistent storage survives container/server restarts (Docker volume, cloud disk)
- [ ] Backups scheduled, and one restore tried (see [Operations](operations.md#back-up))
- [ ] Optional: journal for full event log: `--journal /var/lib/clasp/journal.db`
- [ ] Optional: in-memory journal for testing: `--journal-memory`

## App Config

- [ ] Application config loaded: `--app-config config/myapp.json`
- [ ] Write rules tested against your access patterns
- [ ] Snapshot visibility rules configured

## Limits

- [ ] Parameter TTL configured: `--param-ttl 3600`
- [ ] Signal TTL configured: `--signal-ttl 3600`
- [ ] Maximum sessions set for the clients you expect: `--max-sessions 500` (default 1000, 0 for no limit)
- [ ] Session timeout configured: `--session-timeout 300`
- [ ] Drain timeout set for graceful shutdown: `--drain-timeout 30`

## Monitoring

- [ ] Log level set to `info` (not `debug` or `trace` in production)
- [ ] Structured logging enabled: `LOG_FORMAT=json`
- [ ] Optional: metrics endpoint exposed: `--metrics-port 9090`
- [ ] Health check configured: `--health-port` with `/healthz` (liveness) and `/readyz` (readiness)
- [ ] Alerts set on health, memory, drops and disk (see [Operations](operations.md#metrics-and-alerts))
- [ ] Container logs rotated (Docker keeps them without limit by default)
- [ ] Log aggregation configured (journald, Docker logging driver, or cloud logging)

## Networking

- [ ] Relay ports (7330, 7350) not exposed directly: traffic goes through reverse proxy
- [ ] Firewall configured: allow 80/443, block direct relay ports
- [ ] DNS records point to the server or load balancer
- [ ] WebSocket upgrade headers forwarded by reverse proxy / load balancer
- [ ] File-descriptor limit raised so connections are not capped near 1000 (`LimitNOFILE`, `ulimit -n`, or Compose `nofile`)
- [ ] Host sysctls tuned for the connection target (`net.core.somaxconn`, socket buffer caps, `net.netfilter.nf_conntrack_max` with Docker or a firewall). See [Scaling and Tuning](scaling.md)

## Optional Features

- [ ] Federation configured: `--federation-hub`, `--federation-id`, `--federation-namespace`
- [ ] Federation token secured: `--federation-token`
- [ ] Rules engine loaded: `--rules ./rules.json`
- [ ] MQTT bridge enabled: `--mqtt-port 8883 --mqtt-tls` with `--cert` and `--key` (built with `mqtt-server`; on an authenticated relay, MQTT clients send a token as the password, so the relay warns about plaintext MQTT unless given `--allow-plaintext-mqtt`)
- [ ] OSC bridge enabled: `--osc-port 8000` (built with `osc-server`; OSC has no authentication, so an authenticated relay warns unless given `--allow-unauthenticated-osc`, and the port stays off untrusted networks)
- [ ] Rendezvous only if you need WAN discovery: `--rendezvous-port 7340 --rendezvous-ttl 300`, with `--auth-port` so registering and discovering need a token

## Upgrades

- [ ] Relay image pinned to a version or digest, not `:latest`
- [ ] Upgrade and rollback steps read before they are needed (see [Operations](operations.md#upgrade))

## Cluster

Only for several relays acting as one; see [Running a Cluster](cluster.md).

- [ ] Every pod built with the same features (`full`, or `nats` plus what you use) and Rust 1.89 or later
- [ ] NATS reachable by relay pods only, never by clients
- [ ] NATS authentication on: `NATS_USER` and `NATS_PASSWORD`, `NATS_TOKEN`, or `NATS_CREDS`, passed through the environment rather than flags
- [ ] NATS TLS on: `--nats-require-tls`, with `--nats-tls-ca` for a private CA
- [ ] NATS server limited to the relay's subjects (see `deploy/relay/config/nats-cluster.conf`), with `max_payload` of at least 1 MB
- [ ] Every pod started with the same `--token-signing-key`, so a token issued on one pod is accepted on all of them
- [ ] `--pod-id` set to the pod or host name for readable logs (a random suffix is added either way)
- [ ] `--state-backend kv` (params in NATS JetStream key-value buckets, NATS 2.11+) or `--state-backend defra` (one DefraDB for all pods), if clients read parameters they were not subscribed to when they were written
- [ ] `--redis-url` (Redis 6.2+ or Valkey), optional: P2P signals cross pods over NATS without it; it only lets a sender learn at once (404) that a session on a crashed pod is gone
- [ ] Same `--replay-pattern` list on every pod, NATS running with JetStream on a persistent volume, if clients use resumable subscriptions
- [ ] `--persist` not used (each pod would restore its own snapshot)
- [ ] Orchestrator termination grace period longer than `--drain-timeout`

## Example Production Command

A production relay behind a reverse proxy on the same machine, with the checklist items that apply:

```bash
RUST_LOG=info LOG_FORMAT=json clasp-relay \
  --host 127.0.0.1 \
  --auth-port 7350 \
  --auth-db /var/lib/clasp/auth.db \
  --trusted-proxy 127.0.0.1 \
  --cors-origin https://app.yourdomain.com \
  --admin-token /var/lib/clasp/admin.token \
  --token-ttl 86400 \
  --health-port 7360 \
  --journal /var/lib/clasp/journal.db \
  --persist /var/lib/clasp/state.json \
  --persist-interval 30 \
  --app-config /etc/clasp/app.json \
  --param-ttl 3600 \
  --signal-ttl 3600 \
  --max-sessions 500 \
  --session-timeout 300 \
  --drain-timeout 30
```

Without a proxy, drop `--host` and `--trusted-proxy` and add `--ws-tls --cert cert.pem --key key.pem`. The auth API stays plain HTTP, so it still needs a proxy before passwords cross a network. [Cloud Deployment](cloud.md) has this command as a systemd unit.

## Next Steps

- [Operations](operations.md): backups, monitoring, upgrades and rollback
- [Auth overview](../auth/README.md): configure authentication and pairing
- [App Config](../server/app-config.md): configure application rules
- [TLS setup](../auth/tls.md): detailed certificate configuration
