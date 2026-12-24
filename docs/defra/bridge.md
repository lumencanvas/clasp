---
title: Signal Bridge
description: Real-time DefraDB change notifications via CLASP signals
order: 5
---

# Signal Bridge

The `clasp-defra-bridge` crate creates a bidirectional bridge between DefraDB document mutations and CLASP real-time signals. Database changes become subscribable signals; CLASP writes update documents.

## Address Convention

DefraDB documents map to CLASP addresses:

```
/defra/{collection}/{docID}          whole document (EMIT on create)
/defra/{collection}/{docID}/{field}  specific field (SET on update)
/defra/{collection}/{docID}/deleted  EMIT of null on delete
```

The watcher polls each collection every 500 ms by default (`with_poll_interval()`), and its first poll sends an EMIT for every document already there. The writer updates documents that exist; it does not create them.

CLASP clients subscribe with wildcards:

```rust
// All temperature changes across all sensors
client.on("/defra/SensorData/*/temperature", |value, addr| { ... }).await?;

// Any change to user profiles
client.on("/defra/User/**", |value, addr| { ... }).await?;
```

## Architecture

```
DefraDB                          CLASP Router
  |                                   |
  |  DefraWatcher (polls)             |
  |  ---------------------->          |
  |  EMIT /defra/User/abc {name: "alice"}
  |                                   |
  |                                   |  clients subscribe
  |                                   |  to /defra/User/**
  |                                   |
  |  DefraWriter (subscribes)         |
  |  <----------------------          |
  |  SET /defra/User/abc/name "bob"   |
  |                                   |
```

## Usage

```rust
use clasp_defra_bridge::{DefraBridge, SignalSender, SignalReceiver};
use std::time::Duration;

let bridge = DefraBridge::new("http://localhost:9181", vec!["User".into(), "SensorData".into()])
    .with_echo_ttl(Duration::from_secs(10));

bridge.run(sender, receiver, shutdown).await?;
```

## Echo Prevention

The bridge has an `OriginTracker` for feedback loops. When the bridge writes a change to DefraDB (from a CLASP signal), it records the address with a TTL. The watcher does not check the tracker yet, so it sends that change back to CLASP on the next poll. The value is the one CLASP wrote, and writing it to DefraDB again leaves the document as it was, so the loop ends there.

Default TTL: 5 seconds. Configurable via `with_echo_ttl()`.

## Trait Injection

The bridge depends on `SignalSender` and `SignalReceiver` traits, not `clasp-client` directly:

```rust
#[async_trait]
pub trait SignalSender: Send + Sync {
    async fn set(&self, address: &str, value: Value) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
    async fn emit(&self, address: &str, value: Value) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
}
```

This enables mock-based unit testing without a running CLASP router.
