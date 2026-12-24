# clasp-federation

Router-to-router state sharing for multi-site CLASP deployments.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **Hub/Leaf Topology**: a central hub with leaf routers connected to it
- **Namespace Ownership**: each router declares the address patterns it owns
- **State Synchronization**: the snapshot after WELCOME, then the hub's writes to the leaf's namespaces as they happen
- **Revision Vectors**: each link tracks the revision of every param it received
- **Loop Prevention**: a link does not forward a message back to the peer it came from
- **Reconnect Settings**: delay and attempt limit for the code that runs the link (the relay's leaf reconnects with them)
- **Resource Limits**: bounded pattern counts and revision entries

## Installation

```toml
[dependencies]
clasp-federation = "5.0"
```

## Usage

### Leaf Configuration

```rust
use clasp_federation::{FederationConfig, FederationMode, FederationManager};

let config = FederationConfig {
    mode: FederationMode::Leaf {
        hub_endpoint: "ws://hub.example.com:7330".to_string(),
    },
    router_id: "site-a-router".to_string(),
    owned_namespaces: vec!["/site-a/**".to_string()],
    auth_token: Some("cap_...".to_string()),
    auto_reconnect: true,
    ..Default::default()
};

let mut manager = FederationManager::new(config);
```

### Hub Configuration

Hub mode accepts inbound federation peers. Enable it with the `federation` feature of `clasp-router`:

```toml
[dependencies]
clasp-router = { version = "5.0", features = ["federation"] }
```

Inbound peers are detected when they advertise `"federation"` in their HELLO features. On a router with authentication, a peer also needs a `federation:` scope (or `admin`) for each namespace it declares, and a read scope for it. The router handles `DeclareNamespaces`, `RequestSync`, `RevisionVector`, and `SyncComplete` operations.

### Relay Usage

```bash
# Both need a clasp-relay built with the `federation` feature
cd deploy/relay && cargo build --release --features federation

# Start as hub (accepts inbound federation peers)
clasp-relay --ws-port 7330

# Start as leaf (connects to hub)
clasp-relay --ws-port 7331 \
    --federation-hub ws://hub:7330 \
    --federation-id site-a \
    --federation-namespace "/site-a/**"
```

See [Federation](https://docs.clasp.to/server/federation) for tokens and TLS.

### Working with the Manager

```rust
// Create federation links from established transport connections
let link = manager.create_link(transport_sender);

// Process events from federation links
let mut rx = manager.take_event_receiver().unwrap();
while let Some(event) = rx.recv().await {
    manager.process_event(&event).await;
}

// Query peer state
let peers = manager.active_peers().await;
let count = manager.peer_count().await;
let info = manager.peer_info("site-b-router").await;

// Check if an address should be forwarded to federation
let should_fwd = manager.should_forward("/site-b/lights/1", None).await;
let targets = manager.peers_for_address("/site-b/lights/1", None).await;
```

## Architecture

```
  Site A (Leaf)                    Hub                     Site B (Leaf)
 ┌──────────────┐           ┌──────────────┐           ┌──────────────┐
 │ CLASP Router │           │ CLASP Router │           │ CLASP Router │
 │              │◄─────────►│              │◄─────────►│              │
 │ /site-a/**   │ WebSocket │   (hub mode) │ WebSocket │ /site-b/**   │
 └──────┬───────┘           └──────┬───────┘           └──────┬───────┘
        │                          │                          │
   Local Clients              Hub Clients               Local Clients
```

**Message flow (relay leaf):**

1. A client of the hub sets `/site-a/lights/1/brightness`
2. The hub sends the SET to Site A's leaf, whose declared namespace `/site-a/**` covers it
3. Site A applies the value and delivers it to its local subscribers

The relay's leaf does not forward the writes of its own clients to the hub: they stay on the leaf. `FederationLink::forward_set` and `forward_publish` exist for code that wants to send them.

**Loop prevention:** `forward_set` and `forward_publish` take the id of the router a message came from and do not send it back to that peer. `should_forward` and `peers_for_address` take an origin to leave out.

## Handshake Sequence

```
  Leaf                                    Hub
   │                                       │
   │──── HELLO (features: [federation]) ──►│
   │                                       │
   │◄─── WELCOME ──────────────────────────│
   │◄─── Snapshot (params the token reads) │
   │                                       │
   │──── DeclareNamespaces ───────────────►│
   │     ["/site-a/**"]                    │  hub subscribes the leaf's
   │                                       │  session to /site-a/**
   │◄─── ACK ──────────────────────────────│
   │                                       │
   │◄─── SETs and PUBLISHes under /site-a/**
```

The leaf applies the snapshot after WELCOME as remote SETs. A peer that sends `RequestSync` for a pattern inside its declared namespaces gets a snapshot of it followed by `SyncComplete`.

## Configuration Reference

### FederationConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `mode` | `FederationMode` | `Hub` | Operating mode |
| `router_id` | `String` | UUID v4 | Unique router identity |
| `owned_namespaces` | `Vec<String>` | `["/**"]` | Namespace patterns this router owns |
| `auth_token` | `Option<String>` | `None` | Authentication token for peers |
| `auto_reconnect` | `bool` | `true` | Reconnect on disconnect (read by the code that runs the link, such as the relay's leaf) |
| `reconnect_delay` | `Duration` | 5s | Delay between reconnect attempts |
| `max_reconnect_attempts` | `u32` | `0` (unlimited) | Max reconnect attempts |
| `sync_interval` | `Duration` | 30s | Revision vector exchange interval (not used by the crate yet) |
| `client_name` | `String` | `"clasp-federation"` | Client name in HELLO |
| `features` | `Vec<String>` | `["param","event","stream","federation","noack"]` | Advertised features |

### FederationMode

| Variant | Fields | Description |
|---------|--------|-------------|
| `Hub` | none | Accept inbound federation peers |
| `Leaf` | `hub_endpoint: String` | Connect to a hub |
| `Mesh` | `peers: Vec<String>` | Peer-to-peer (not yet implemented) |

### PeerState

| State | Description |
|-------|-------------|
| `Connecting` | Transport connection in progress |
| `Handshaking` | Connected, performing HELLO/WELCOME handshake |
| `Syncing` | Performing initial state sync |
| `Active` | Fully operational, forwarding messages |
| `Disconnected` | Disconnected, will auto-reconnect if enabled |
| `Failed` | Permanently failed |

### Resource Limits (Router-Enforced)

| Limit | Value | Description |
|-------|-------|-------------|
| `MAX_FEDERATION_PATTERNS` | 1,000 | Max namespace patterns per peer |
| `MAX_REVISION_ENTRIES` | 10,000 | Max entries in a revision vector |

These limits are enforced by the hub router to prevent resource exhaustion from federation peers.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
