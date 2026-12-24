---
title: Rust SDK
description: Build CLASP clients with Rust
order: 3
---

# Rust SDK

The `clasp-client` crate provides an async CLASP client built on tokio. It supports the builder pattern, closure-based subscriptions, all five signal types, automatic reconnection, and optional P2P connectivity.

## Which crate do I need?

| You want to | Use |
|---|---|
| Connect an app to a router (most apps) | `clasp-client`, and `clasp-core` for `Value`, `Ttl` and the message types |
| Run a server | [`clasp-relay`](../deployment/relay.md), a program, not a library |
| Embed a router in your own program | `clasp-router` |
| Run on a microcontroller | [`clasp-embedded`](embedded.md) |
| Connect OSC, MIDI, MQTT, DMX and others | the `clasp bridge` command from `clasp-cli`, or `clasp-bridge` as a library |
| Encrypt end to end | `clasp-crypto` |

The other crates (`clasp-transport`, `clasp-journal`, `clasp-rules`, `clasp-registry`, `clasp-caps`, `clasp-federation` and more) are parts of the router and relay. Add one directly only to extend those. All are listed in [Rust Crates](../reference/rust-crates.md).

## Installation

Add the crates to your `Cargo.toml`:

```bash
cargo add clasp-client clasp-core
```

Or manually:

```toml
[dependencies]
clasp-client = "5.0"
clasp-core = "5.0"
tokio = { version = "1", features = ["full"] }
```

## Connecting

### Builder Pattern

```rust
use clasp_client::ClaspBuilder;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = ClaspBuilder::new("ws://localhost:7330")
        .name("Sensor Hub")
        .reconnect(true)
        .reconnect_interval(3000)
        .features(vec!["param".into(), "event".into(), "stream".into()])
        .connect()
        .await?;

    println!("Connected, session: {:?}", client.session_id());
    Ok(())
}
```

### Quick Connect

For simple cases, skip the builder:

```rust
use clasp_client::Clasp;

let client = Clasp::connect_to("ws://localhost:7330").await?;
```

### Builder Methods

| Method | Description |
|---|---|
| `ClaspBuilder::new(url)` | Create a builder with the router URL |
| `.name(s)` | Client display name |
| `.token(s)` | CPSK auth token |
| `.reconnect(bool)` | Allow auto-reconnect (default `true`). It takes effect only once `start_reconnect_loop()` runs; see [Reconnection](#reconnection-and-connection-lifecycle) |
| `.reconnect_interval(ms)` | Delay between reconnect attempts (milliseconds) |
| `.features(vec)` | Signal types the client handles: `param`, `event`, `stream`, `gesture`, `timeline`. Other names are ignored |
| `.p2p_config(config)` | Turn on P2P with a `clasp_core::P2PConfig` (feature `p2p`); see [P2P](#p2p) |
| `.connect()` | Connect and return `Result<Clasp>` |

## Setting and Getting State

State is the primary data model in CLASP. Values set at an address persist on the router and are delivered to late joiners.

```rust
use clasp_core::Value;
use serde_json::json; // cargo add serde_json

// Write state
client.set("/lights/brightness", 0.8).await?;
client.set("/lights/color", Value::from(json!({"r": 255, "g": 100, "b": 0}))).await?;

// Read state from the router (async round-trip)
let brightness = client.get("/lights/brightness").await?;
println!("Brightness: {:?}", brightness);

// None if the router says nothing is set there. A 5.0 router answers at
// once; an older one does not answer, and this fails with Timeout after 5 s.
let maybe = client.get_optional("/lights/unset").await?;

// Read from local cache (no network call; current only while a subscription matches the address)
if let Some(cached) = client.cached("/lights/brightness") {
    println!("Cached: {:?}", cached);
}
```

### Per-Message TTL

Use `set_with_ttl()` to make values expire automatically on the router:

```rust
use clasp_core::{Ttl, Value};

// Sliding TTL: resets countdown on every new set to the same address
client.set_with_ttl("/lights/brightness", Value::Float(0.8), Ttl::Sliding(60)).await?;

// Absolute TTL: expires 300s after the last set
client.set_with_ttl("/lights/brightness", Value::Float(0.8), Ttl::Absolute(300)).await?;

// Never expires, even on a router with a default TTL (set() uses that default)
client.set_with_ttl("/lights/brightness", Value::Float(0.8), Ttl::Never).await?;
```

| Variant | Description |
|---|---|
| `Ttl::Sliding(secs)` | Expires after `secs` seconds without a write |
| `Ttl::Absolute(secs)` | Expires `secs` seconds after the last write |
| `Ttl::Never` | Never expires. A plain `set()` gets the router's default TTL (`--param-ttl` on the relay, 1 hour by default) |

## Subscriptions

Subscribe to addresses or wildcard patterns with closure callbacks:

```rust
// Exact address
client.subscribe("/lights/brightness", |value, address| {
    println!("Brightness changed: {:?}", value);
}).await?;

// Single-level wildcard
client.subscribe("/sensors/*", |value, address| {
    println!("{}: {:?}", address, value);
}).await?;

// Multi-level wildcard
client.subscribe("/sensors/**", |value, address| {
    println!("Deep sensor {}: {:?}", address, value);
}).await?;

// Unsubscribe: subscribe() returns a u32 subscription id
let id = client.subscribe("/sensors/*", |value, address| {
    println!("{}: {:?}", address, value);
}).await?;
client.unsubscribe(id).await?;
```

### Wildcard Patterns

| Pattern | Matches | Example Match |
|---|---|---|
| `/sensors/temperature` | Exact address | `/sensors/temperature` |
| `/sensors/*` | Any single level under `/sensors/` | `/sensors/humidity` |
| `/sensors/**` | Any depth under `/sensors/` | `/sensors/room/1/temp` |

### Limits

`subscribe_with` asks the router to send a subscription fewer updates: at most `max_rate` a second for each address (the latest value is always sent last), and none for a numeric change smaller than `epsilon` (a param's value, or a stream sample's). Only params and streams are thinned. The router applies limits per connection: when several of your subscriptions match an address, it uses the least restrictive (one without limits means every update to that address is sent), and each matching callback gets the same updates. The limits are sent again after a reconnect.

```rust
use clasp_client::SubscribeLimits;

client
    .subscribe_with(
        "/mixer/*/level",
        SubscribeLimits::max_rate(30).with_epsilon(0.01),
        |value, address| println!("{} = {:?}", address, value),
    )
    .await?;
```

### Resumable Subscriptions

On a relay started with `--replay-pattern`, a resumable subscription gets the logged Events it missed while disconnected. The client keeps a cursor per subscription, drops repeats, and resubscribes with the cursor after a reconnect. The client reconnects only if `start_reconnect_loop()` is running (see [Reconnection](#reconnection-and-connection-lifecycle)); without it, save `client.cursor(id)` and pass it to `subscribe_resumable` on a new client. See [Event Replay](../core/replay.md).

```rust
// None: from now. Some(0): everything the relay holds. Some(cursor): after it.
let id = client
    .subscribe_resumable("/chat/**", saved_cursor, |value, address| {
        println!("{address}: {value:?}");
    })
    .await?;

// Save it to resume in a later run.
let cursor: Option<u64> = client.cursor(id);
```

If the cursor is older than the log, the relay sends ERROR 410 (see `client.last_error()`) and replays what it still has.

## Signal Types

CLASP defines five signal types. `set()` handles persistent state (Param signals). The other four are for transient signals.

### Events

Fire-and-forget notifications. Not stored as state, not delivered to late joiners.

```rust
client.emit("/alerts/motion-detected", Value::from(
    json!({"zone": "lobby", "confidence": 0.95})
)).await?;

client.emit("/cues/go", Value::Null).await?;
```

### Streams

High-rate continuous data.

```rust
use std::time::Duration;

loop {
    let level = read_audio_level();
    client.stream("/audio/level", Value::Float(level)).await?;
    tokio::time::sleep(Duration::from_millis(16)).await; // ~60Hz
}
```

### Gestures

Phased interaction signals with a lifecycle: `Start`, `Move`, then `End` or `Cancel`. The second argument is a `u32` id that ties the phases of one gesture together, such as a finger or a pointer.

```rust
use clasp_client::GesturePhase;

client.gesture("/input/fader", 1, GesturePhase::Start, 0.0).await?;
client.gesture("/input/fader", 1, GesturePhase::Move, 0.5).await?;
client.gesture("/input/fader", 1, GesturePhase::End, Value::Null).await?;
```

### Timelines

Keyframe automation: times are microseconds from the start. The router delivers a timeline; it does not play it. Subscribers get it as a map value; `TimelineData::from_value` reads it back and `TimelinePlayer` plays it.

```rust
use clasp_core::{EasingType, TimelineData, TimelineKeyframe};

let keyframe = |time, value: f64, easing| TimelineKeyframe {
    time,
    value: value.into(),
    easing,
    bezier: None,
};
client
    .timeline(
        "/lights/brightness",
        TimelineData::new(vec![
            keyframe(0, 0.0, EasingType::Linear),
            keyframe(1_000_000, 1.0, EasingType::EaseOut),
            keyframe(4_000_000, 0.0, EasingType::Linear),
        ]),
    )
    .await?;

client
    .subscribe("/lights/brightness", |value, _| {
        if let Some(timeline) = TimelineData::from_value(&value) {
            println!("{} keyframes", timeline.keyframes.len());
        }
    })
    .await?;
```

## Bundles

Group multiple operations into a single message. The router checks every entry before it applies any, and refuses the whole bundle if one may not be written; see [Bundles](../core/bundles.md).

```rust
use clasp_core::{Message, SetMessage};

let set = |address: &str, value: f64| {
    Message::Set(SetMessage {
        address: address.into(),
        value: value.into(),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
};
client
    .bundle(vec![set("/lights/1/brightness", 0.8), set("/lights/2/brightness", 0.6)])
    .await?;

// Applied by the router at a time on its clock (microseconds)
client
    .bundle_at(vec![set("/lights/1/brightness", 0.0)], client.time() + 2_000_000)
    .await?;
```

See `examples/rust/bundles_and_scheduling.rs` for events in a bundle.

## Connection State and Errors

The Rust client has no connection lifecycle callbacks. Poll its state instead:

```rust
if !client.is_connected() {
    println!("Disconnected");
}

// What the router said about itself in WELCOME (None before connecting).
// A router with an event log lists `resume`; a 5.0 router lists `getid`.
if let Some(server) = client.server() {
    println!("{} v{}: {:?}", server.name, server.version, server.features);
    if !server.has("resume") {
        println!("No event log: missed events are not replayed");
    }
}

// The last ERROR the router sent, if any
if let Some(err) = client.last_error() {
    eprintln!("Error {}: {}", err.code, err.message);
    client.clear_error();
}
```

## Auth

Pass a CPSK token to authenticate with the router:

```rust
let client = ClaspBuilder::new("ws://localhost:7330")
    .name("Secure Client")
    .token("cpsk_a1b2c3d4e5f6...")
    .connect()
    .await?;
```

The router validates the token during the HELLO handshake. If it refuses the token (unknown, revoked or expired), `connect()` returns `ClientError::TokenRefused`. A token that lacks the scope for an operation still connects; the router answers that operation with an ERROR. See [Auth](../auth/README.md) for token generation and scope configuration.

## Feature Flags

The `clasp-client` crate supports optional features via Cargo feature flags:

```toml
[dependencies]
clasp-client = { version = "5.0", features = ["p2p"] }
```

| Feature | Description |
|---|---|
| `p2p` | Enable peer-to-peer WebRTC connectivity (`connect_to_peer`, `send_p2p`, `on_p2p_event`) |

### P2P

When the `p2p` feature is enabled and the client is built with `.p2p_config(...)`, it can connect to another client directly. Without `p2p_config`, `connect_to_peer` and `send_p2p` return an error.

```rust
use clasp_client::{ClaspBuilder, P2PEvent, SendResult};
use clasp_core::P2PConfig;

let client = ClaspBuilder::new("ws://localhost:7330")
    .p2p_config(P2PConfig::default())
    .connect()
    .await?;

client.on_p2p_event(|event| {
    if let P2PEvent::Data { peer_session_id, data, .. } = event {
        println!("{} bytes from {}", data.len(), peer_session_id);
    }
});

// The other client's session_id()
client.connect_to_peer(&peer_session_id).await?;
match client.send_p2p(&peer_session_id, "hello".into(), true).await? {
    SendResult::P2P => println!("sent directly"),
    SendResult::Relay => println!("sent through the router"),
}
```

See [P2P & WebRTC](../core/p2p.md) and `examples/rust/p2p_webrtc.rs`.

## Error Handling

All async operations return `Result` types. Handle errors with standard Rust patterns:

```rust
use clasp_client::{ClaspBuilder, ClientError};

match ClaspBuilder::new("ws://localhost:7330")
    .name("My App")
    .connect()
    .await
{
    Ok(client) => {
        println!("Connected: {:?}", client.session_id());
    }
    Err(ClientError::TokenRefused { code, message }) => {
        eprintln!("Token refused ({}): {}", code, message);
    }
    Err(ClientError::ConnectionFailed(reason)) => {
        eprintln!("Could not connect: {}", reason);
    }
    Err(e) => {
        eprintln!("Unexpected error: {:?}", e);
    }
}
```

A token the router refuses ends in `TokenRefused` with the code: 300 (unauthorized) or 302 (expired). Writes do not wait for an answer, so a write the token may not make does not fail `set()`; the router sends ERROR 301, which `client.last_error()` returns.

Connection state can be checked at any time:

```rust
if client.is_connected() {
    client.set("/status/alive", Value::Bool(true)).await?;
}
```

## Time

Access synchronized server time:

```rust
let server_time = client.time(); // microseconds
```

## Reconnection and Connection Lifecycle

`.reconnect(true)` on the builder (the default) does not reconnect on its own. `connect()` returns a plain `Clasp`; to reconnect after a dropped connection, wrap it in an `Arc` and start the reconnect loop:

```rust
use std::sync::Arc;
use clasp_client::ClaspBuilder;

let client = Arc::new(
    ClaspBuilder::new("ws://localhost:7330")
        .name("Resilient App")
        .reconnect(true)
        .reconnect_interval(3000) // milliseconds
        .connect()
        .await?,
);
client.start_reconnect_loop();
```

The loop waits `reconnect_interval` times 1.5 to the power of the attempt number, capped at 30 seconds, and gives up after 10 failed attempts in a row. It stops at once if the router refuses the token (ERROR 300, or 302 when it has expired), since the same token cannot succeed; `client.last_error()` then holds that error. A 5.0 router also closes a session when its token expires or is revoked, so a long-lived client ends up here when its token runs out: connect again with a new token. `start_reconnect_loop()` does nothing if the builder was given `.reconnect(false)`.

On successful reconnect, all subscriptions are re-established (resumable ones with their cursor) and the router sends a fresh SNAPSHOT, so each callback gets the current values once again. Call `client.close()` to disconnect without triggering auto-reconnect.

## Examples

Working examples in `examples/rust/`:

| File | Description |
|------|-------------|
| `basic-client.rs` | Basic connection and value publishing |
| `signal_types.rs` | All five signal types in action |
| `bundles_and_scheduling.rs` | Atomic and scheduled bundles |
| `p2p_webrtc.rs` | Peer-to-peer communication via WebRTC |
| `late_joiner.rs` | Late-joiner state synchronization |
| `security_tokens.rs` | CPSK token authentication |
| `embedded-server.rs` | Embedded CLASP router |
| `encrypted-client.rs` | E2E encrypted client with `clasp-crypto` |

They are the examples of the `clasp-examples` workspace crate. Run one with:

```bash
cargo run -p clasp-examples --example basic-client
cargo run -p clasp-examples --features p2p --example p2p_webrtc
```

## E2E Encryption

The `clasp-crypto` crate adds client-side AES-256-GCM encryption. The router never sees plaintext.

```rust
use clasp_crypto::{E2ESession, E2ESessionConfig, MemoryKeyStore};
use std::{sync::Arc, time::Duration};

let store = Arc::new(MemoryKeyStore::new());
let mut session = E2ESession::new(E2ESessionConfig {
    identity_id: "device-1".into(),
    base_path: "/myapp/signals".into(),
    store,
    on_key_change: None,
    password_hash: None,
    rotation_interval: Some(Duration::from_secs(3600)),
    on_rotation: None,
    max_announcement_age: None,
});
session.start().await?;
session.enable_encryption().await?;

let envelope = session.encrypt("/myapp/signals/fader", r#"{"fader": 0.75}"#)?;
let plaintext = session.decrypt("/myapp/signals/fader", &envelope).await?;
```

Enable the `client` feature for the `CryptoClient` wrapper that handles encryption transparently over a `Clasp` instance. See [E2E Encryption](../auth/e2e-encryption.md) for the full protocol description.

## WASM Transforms

The `clasp-lens` crate provides a LensVM host for loading custom signal transforms as WASM modules. Enable the `lens` feature on `clasp-bridge` to use `Transform::Wasm` in signal routes.

```rust
use clasp_lens::LensHost;
use serde_json::json;

let wasm_bytes = std::fs::read("scale.wasm")?;
let mut host = LensHost::new(&wasm_bytes)?;
host.set_params(json!({"scale_factor": 2.0, "offset": 0.0}));

let output = host.transform(&json!({"value": 0.5}))?;
```

See [WASM Transforms](../transforms/wasm-transforms.md) for the full guide and [Authoring Lenses](../transforms/authoring-lenses.md) for writing custom modules.

## Next Steps

- [Core Concepts](../concepts/architecture.md): understand signals, state, and the router model
- [Protocol Bridges](../protocols/README.md): connect CLASP to OSC, MIDI, MQTT, and more
- [WASM Transforms](../transforms/wasm-transforms.md): custom signal transforms via WebAssembly
- [Auth & E2E Encryption](../auth/README.md): CPSK tokens, capability delegation, and E2E encryption
- [DefraDB Integration](../defra/README.md): peer-to-peer config sync and access control
- [P2P & WebRTC](../core/p2p.md): direct peer-to-peer connections
- [Embedded SDK](embedded.md): run CLASP on microcontrollers
- [JavaScript SDK](javascript.md): build CLASP clients with JavaScript
- [Python SDK](python.md): build CLASP clients with Python
