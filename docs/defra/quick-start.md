---
title: Quick Start
description: Get DefraDB running with CLASP in 5 minutes
order: 1
---

# Quick Start

## 1. Start DefraDB

```bash
# Single node (development)
docker run -d --name defra -p 9181:9181 sourcenetwork/defradb:1.2.0 \
  start --url 0.0.0.0:9181 --no-keyring

# Verify it's running
curl http://localhost:9181/health-check
# "Healthy"
```

## 2. Start CLASP Router with DefraDB Journal

Build the router with DefraDB support:

```bash
cargo build --release -p clasp-router-server --features journal-defra
```

Start with DefraDB as the journal backend:

```bash
./target/release/clasp-router \
  --listen 0.0.0.0:7330 \
  --journal \
  --journal-backend defra \
  --journal-defra-url http://localhost:9181
```

The router provisions schemas automatically when it starts. SETs and PUBLISHes are journaled to DefraDB asynchronously.

`clasp-relay` (built with the `defra` feature, as the Docker image is) takes `--journal FILE --journal-backend defra --defra-url http://localhost:9181`; it needs `--journal` to turn the journal on but does not use the file.

## 3. Connect a Client

```rust
use clasp_client::ClaspBuilder;
use clasp_core::Value;

let client = ClaspBuilder::new("ws://localhost:7330")
    .name("my-app")
    .connect()
    .await?;

// This value persists in DefraDB
client.set("/lights/brightness", Value::Float(0.8)).await?;
```

Kill the router, restart it. The value is still there: recovered from DefraDB on startup.

## 4. Two-Node Setup (P2P Sync)

```bash
cd tests/defra
bash setup.sh
```

This starts two DefraDB nodes, provisions schemas, and configures bidirectional P2P replication. Start two routers:

```bash
# Router A -> DefraDB node 1
clasp-router --listen 0.0.0.0:7330 --journal --journal-backend defra \
  --journal-defra-url http://localhost:9181

# Router B -> DefraDB node 2
clasp-router --listen 0.0.0.0:7331 --journal --journal-backend defra \
  --journal-defra-url http://localhost:9182
```

DefraDB copies Router A's journal entries to node 2 within seconds. Router B does **not** pick them up while it runs: a router reads its journal only once, at startup. Set `/lights/brightness` on Router A, wait for the sync, then restart Router B, and it recovers the value.

For values that appear on the other router while both run, use one of these:

- the [state store](state-store.md), `clasp-relay --state-backend defra`, which polls DefraDB for remote changes (every 5 seconds by default)
- a [cluster](../deployment/cluster.md) over NATS, which carries each write to the other pods at once

## Available Journal Backends

Each needs `--journal` and a `clasp-router` built with the feature named.

| Backend | Flag | Feature | Use Case |
|---------|------|---------|----------|
| Memory | `--journal-backend memory` (the default) | `journal` | Development, no persistence |
| SQLite | `--journal-backend sqlite --journal-path ./journal.db` | `journal-sqlite` | Single node, persistent |
| DefraDB | `--journal-backend defra --journal-defra-url URL` | `journal-defra` | Entries copied to other nodes; a router reads them at startup |
