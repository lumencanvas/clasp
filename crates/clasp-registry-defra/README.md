# clasp-registry-defra

DefraDB backend for the CLASP entity registry. Implements the `EntityStore` trait from `clasp-registry`, enabling P2P-synced device, user, and service identities.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Usage

```rust
use clasp_registry_defra::DefraEntityStore;
use clasp_registry::EntityStore;

let store = DefraEntityStore::connect("http://localhost:9181").await?;

// CRUD
store.create(&entity).await?;
let found = store.get(&entity_id).await?;
store.update_status(&entity_id, EntityStatus::Revoked).await?;

// Search
let devices = store.find_by_tag("lighting").await?;
let local = store.find_by_namespace("/venue/main").await?;
```

## What syncs

When two programs use DefraDB-backed entity stores pointed at peered DefraDB nodes, entity registrations, status changes, and revocations propagate automatically via Merkle CRDTs. `clasp-relay` does not use this crate: its `--registry-db` is SQLite.

## License

MIT OR Apache-2.0
