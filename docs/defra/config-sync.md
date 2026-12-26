---
title: Configuration Sync
description: P2P configuration management with version history
order: 4
---

# Configuration Sync

The `clasp-config-defra` crate stores CLASP configurations in DefraDB, enabling P2P sync between team members, version history, and snapshot management.

## Config Types

| Type | What it stores |
|------|---------------|
| `RouterConfig` | Host, port, transports, security, TTL, features |
| `ConnectionConfig` | Router URL, transport, token, reconnect settings |
| `BridgeConfig` | Protocol, source/target addresses, mappings |
| `RuleConfig` | Triggers, conditions, actions, cooldown |
| `ConfigSnapshot` | Full capture of all config types above |

## Usage

```rust
use clasp_config_defra::{DefraConfigStore, RouterConfig, ConfigSnapshot};

let store = DefraConfigStore::new("http://localhost:9181").await?;

// Save a router config (upserts by config_id)
let config = RouterConfig::new("main-router", "Studio Router", "alice");
store.save_router(&config).await?;

// List configs by owner
let my_routers = store.list_routers_by_owner("alice").await?;

// Save a snapshot (it holds the configs you put in it)
let mut snapshot = ConfigSnapshot::new("snapshot-id", "Before the show", "alice");
snapshot.routers = store.list_routers().await?;
store.save_snapshot(&snapshot).await?;

// Read a snapshot back (to roll back, save its configs again)
let old = store.get_snapshot("snapshot-id").await?;

// JSON import/export (compatible with file-based config)
let json = store.export_json().await?;
store.import_json(&json, "alice").await?;
```

## P2P Config Sync

When two team members use `DefraConfigStore` pointed at peered DefraDB nodes, config changes propagate automatically:

1. Alice saves a router config on her machine
2. DefraDB replicates the document to Bob's node via Merkle CRDTs
3. Bob's `DefraConfigStore` sees the new config on its next query

Concurrent edits merge deterministically: DefraDB's LWW register keeps the same one of the writes on every node.

## Version History

DefraDB stores every document mutation as a node in a Merkle DAG. Use `config_history()` to walk previous versions:

```rust
let history = store.config_history("main-router", "ClaspRouterConfig").await?;
// Returns each commit's cid, height, delta and links, newest first
```

## Bridge App Integration

The CLASP Bridge desktop app's **DefraDB** page (Pro, DefraDB) keeps snapshots of the whole setup in a node:

1. Give the node's HTTP address (`http://localhost:9181` by default) and press **Connect**. The app checks it with a GraphQL `{ __typename }` query, as this crate does.
2. **Save a snapshot** stores the patch (devices, jacks, cables and their shaping, with no passwords or codes), the rules and the access settings, with a name, a note and your name. The first save adds the collection `ClaspBridgePatch` (`patchId`, `name`, `note`, `patch`, `rules`, `access`, `owner`, `createdAt`); the patch, rules and access are JSON strings.
3. **Snapshots on the node** lists them newest first. Nodes that are peered sync the collection, so teammates see each other's snapshots. **Open** puts a snapshot's patch on the board, and its rules and access settings when those boxes are ticked; the app asks for passwords again, as with a patch file.
4. **The Studio's journal** keeps the Studio's journal of every change in the same node (the relay's `--journal-backend defra`).

Snapshots have a collection of their own, so tools reading `ClaspConfigSnapshot` through this crate are never handed a Bridge patch.
