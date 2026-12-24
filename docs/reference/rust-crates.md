---
title: Rust Crates
description: Overview of all CLASP Rust crates
order: 10
---

# Rust Crates

CLASP is organized as a collection of Rust crates, each with a specific responsibility. This page provides an overview of every crate, its purpose, key exports, dependencies, and feature flags.

## Crate Map

| Crate              | Purpose                  | Key Exports                                          | Dependencies                       | Feature Flags                                            |
|---------------------|--------------------------|------------------------------------------------------|-------------------------------------|----------------------------------------------------------|
| `clasp-core`        | Types, codec, addressing, state | `Message`, `Value`, `SignalType`, `Address`, `ParamState`, `ConflictStrategy` | None                              | `std` (default), `alloc`                                 |
| `clasp-transport`   | Network transports       | `WebSocketTransport`, `QuicTransport`, `UdpTransport`, `SerialTransport`, `BleTransport` | `clasp-core`                     | `websocket`, `tcp`, `udp`, `quic` (these four are the default), `websocket-tls`, `serial`, `ble`, `webrtc`, `wasm`, `wasm-websocket`, `metrics`, `full` |
| `clasp-client`      | Async client library     | `Clasp`, `ClaspBuilder`                              | `clasp-core`, `clasp-transport`    | `p2p`                                                    |
| `clasp-router`      | Router implementation    | `Router`, `RouterConfig`, `RouterState`              | `clasp-core`, `clasp-transport`, `clasp-bus`, `clasp-presence`; `clasp-journal`, `clasp-rules`, `clasp-state-defra` with their features | `websocket` (default), `websocket-tls`, `quic`, `tcp`, `wasm`, `mqtt-server`, `mqtts`, `osc-server`, `journal`, `rules`, `federation`, `metrics`, `nats`, `defra-state`, `egress-oracle` (tests only), `full` |
| `clasp-bus`         | Cross-pod signal bus     | `SignalBus`, `LocalSignalBus`, `NatsSignalBus`, `SignalDeduper`, `DeliveryEnvelope` | `clasp-core`        | `nats`                                                   |
| `clasp-presence`    | Session presence         | `PresenceStore`, `NoopPresence`, `InMemoryPresence`, `RedisPresence` | None                   | `redis`, `redis-tls`, `conformance`                      |
| `clasp-state-defra` | Durable parameter state  | `DefraStateStore`, `DefraStateConfig`                | `clasp-core`, `clasp-journal-defra` | None                                                        |
| `clasp-bridge`      | Protocol bridges         | `Bridge`, `BridgeConfig`, `AddressMapping`           | `clasp-core`; `clasp-lens` with `lens` | `osc`, `midi`, `artnet`, `dmx`, `mqtt`, `http`, `websocket` (these seven are the default), `sacn`, `socketio`, `lens` |
| `clasp-discovery`   | Service discovery        | `DiscoveryConfig`, `DiscoveryEvent`, `RendezvousServer`, `RendezvousClient` | `clasp-core`, `clasp-transport` | `mdns`, `broadcast` (both default), `rendezvous`         |
| `clasp-embedded`    | no_std MCU client        | `Client`, `Value`, `MiniRouter`                      | None                               | `client` (default), `server`, `alloc`                    |
| `clasp-caps`        | Ed25519 capability tokens| `CapabilityToken`, `CapabilityValidator`             | `clasp-core`                       | None                                                        |
| `clasp-registry`    | Entity registry          | `Entity`, `EntityStore`, `EntityValidator`           | `clasp-core`                       | `sqlite`                                                 |
| `clasp-rules`       | Rules engine             | `Rule`, `RulesEngine`, `Trigger`, `RuleAction`       | `clasp-core`                       | None                                                        |
| `clasp-journal`     | State persistence        | `Journal`, `SqliteJournal`, `MemoryJournal`          | `clasp-core`                       | `sqlite`, `integrity`                                    |
| `clasp-federation`  | Multi-router federation  | `FederationManager`, `FederationConfig`, `FederationLink` | `clasp-core`, `clasp-transport` | None                                                      |
| `clasp-crypto`      | E2E encryption           | `E2ESession`, `CryptoClient`, `MemoryKeyStore`, `FileSystemKeyStore` | `clasp-core` and `clasp-client` with `client` | `client`, `fs-store`                     |
| `clasp-lens`        | LensVM WASM host         | `LensHost`, `LensError`                                  | `wasmtime`                     | None                                                        |
| `clasp-wasm`        | WebAssembly bindings     | `ClaspWasm`                                              | `clasp-core`                  | `console_error_panic_hook` (default), `p2p`              |
| `clasp-identity`    | One Ed25519 identity     | `Identity`, `public_key_to_did`, `public_key_to_peer_id` | None                          | `secp256k1`                                              |

The DefraDB crates (`clasp-journal-defra`, `clasp-registry-defra`, `clasp-config-defra`, `clasp-defra-bridge`, `clasp-defra-transport`) are described in [DefraDB crates](../defra/crates.md). `clasp-test-utils` holds shared test helpers and is not meant for applications.

## Layer Diagram

The crates are organized in dependency layers. Higher layers depend on lower layers, but never the reverse.

```
                        Extensions
    +-----------+-----------+---------+-----------+--------------+
    | clasp-caps| clasp-    | clasp-  | clasp-    | clasp-       | clasp-  |
    |           | registry  | rules   | journal   | federation   | crypto  |
    +-----------+-----------+---------+-----------+--------------+---------+

                        Application
                +-------------+-------------+
                | clasp-client| clasp-router|
                +-------------+-------------+

                        Networking
         +---------------+-----------+-----------------+
         | clasp-        | clasp-    | clasp-          |
         | transport     | bridge    | discovery       |
         +---------------+-----------+-----------------+

                        Foundation
                    +----------------+
                    |   clasp-core   |
                    +----------------+

                        Standalone
                +----------------+------------+
                | clasp-embedded | clasp-wasm |
                +----------------+------------+
```

**Foundation**: `clasp-core` defines the wire protocol, value types, addressing scheme, and state primitives. All other crates (except `clasp-embedded`) depend on it.

**Standalone**: `clasp-embedded` has zero dependencies and targets `no_std` environments (microcontrollers, bare-metal). It implements a minimal subset of the CLASP protocol.

**Networking**: Transport, bridge, and discovery crates handle communication. They depend on `clasp-core`; discovery also uses `clasp-transport`.

**Application**: The client and router crates build on core and transport to provide the main developer-facing APIs.

**Extensions**: Caps, registry, rules, journal, and federation are optional modules that plug into the router or operate alongside it.

## Crate Details

### clasp-core

The foundation crate. Defines the binary wire format, value encoding/decoding, address parsing, parameter state with conflict resolution, and all message types.

```toml
[dependencies]
clasp-core = "5.0"
```

Use this crate directly when building custom tooling that operates at the protocol level or when implementing a new transport.

### clasp-transport

Provides transport implementations that carry CLASP frames over the network. Enable only the transports you need via feature flags to minimize dependencies.

```toml
[dependencies]
clasp-transport = { version = "5.0", features = ["websocket", "quic"] }
```

### clasp-client

The async client library for connecting to a CLASP router. This is the primary crate for most application developers.

```toml
[dependencies]
clasp-client = "5.0"
```

Enable `p2p` for direct peer-to-peer connections via WebRTC:

```toml
[dependencies]
clasp-client = { version = "5.0", features = ["p2p"] }
```

### clasp-router

Embed a CLASP router in your application. See [Router Config](router-config.md) for the full `RouterConfig` reference.

```toml
[dependencies]
clasp-router = "5.0"
```

### clasp-bridge

Protocol bridges translate between CLASP and external protocols (OSC, MIDI, Art-Net, etc.). Enable only the bridges you need.

```toml
[dependencies]
clasp-bridge = { version = "5.0", features = ["osc", "midi"] }
```

### clasp-discovery

Automatic service discovery using mDNS, UDP broadcast, and rendezvous servers.

```toml
[dependencies]
clasp-discovery = "5.0"
```

### clasp-embedded

A `no_std`, zero-dependency client for microcontrollers. Implements a minimal CLASP subset with a small memory footprint.

```toml
[dependencies]
clasp-embedded = "5.0"
```

### clasp-caps

Ed25519-based capability tokens for authentication and authorization. Tokens encode scopes as `action:pattern` pairs (a write scope may name signal types, `write[param]:/mixer/**`) and an optional subject. `CapabilityToken::create_root` makes a bearer token, or a grant when given an audience; `delegate` makes a narrower token from a grant, signed by the grant's audience key. `CapabilityValidator` checks every link of the chain against its trust anchors. See [Capability Tokens](../auth/capability-tokens.md).

```toml
[dependencies]
clasp-caps = "5.0"
```

### clasp-registry

An entity registry backed by SQLite for tracking devices, users, or other domain objects.

```toml
[dependencies]
clasp-registry = { version = "5.0", features = ["sqlite"] }
```

### clasp-rules

A reactive rules engine that evaluates triggers, conditions, and actions against the router's state. See [Rules Schema](rules-schema.md) for the JSON format.

```toml
[dependencies]
clasp-rules = "5.0"
```

### clasp-journal

State persistence with pluggable backends. `MemoryJournal` for testing, `SqliteJournal` for production.

```toml
[dependencies]
clasp-journal = { version = "5.0", features = ["sqlite"] }
```

### clasp-federation

Links routers at separate sites, with each sharing the namespaces it declares. To serve more clients at one site, use a [cluster](../deployment/cluster.md) instead.

```toml
[dependencies]
clasp-federation = "5.0"
```

### clasp-crypto

Client-side E2E encryption using ECDH P-256 key exchange and AES-256-GCM. The router never sees plaintext. Enable `client` for the `CryptoClient` wrapper over a `Clasp` instance, and `fs-store` for `FileSystemKeyStore`.

```toml
[dependencies]
clasp-crypto = { version = "5.0", features = ["client"] }
```

### clasp-wasm

WebAssembly bindings for using CLASP in the browser or any WASM runtime. A client of its own (`ClaspWasm`) on `clasp-core` and the browser's WebSocket, exported to JS with `wasm-bindgen`.

```toml
[dependencies]
clasp-wasm = "5.0"
```

Enable `p2p` for WebRTC peer-to-peer connections in the browser:

```toml
[dependencies]
clasp-wasm = { version = "5.0", features = ["p2p"] }
```

## Using Crates

Most users need only one crate:

| Use Case                        | Crate           | Command                                |
|---------------------------------|-----------------|----------------------------------------|
| Build a client application      | `clasp-client`  | `cargo add clasp-client`               |
| Embed a router in your app      | `clasp-router`  | `cargo add clasp-router`               |
| Work at the protocol level      | `clasp-core`    | `cargo add clasp-core`                 |
| Target a microcontroller        | `clasp-embedded`| `cargo add clasp-embedded`             |
| Bridge to OSC, MIDI, etc.       | `clasp-bridge`  | `cargo add clasp-bridge --features osc`|
| E2E encryption                  | `clasp-crypto`  | `cargo add clasp-crypto --features client` |
| WASM browser client             | `clasp-wasm`    | `cargo add clasp-wasm`                 |

For a full application with an embedded router, bridges, and persistence:

```toml
[dependencies]
clasp-router = "5.0"
clasp-bridge = { version = "5.0", features = ["osc", "midi", "artnet"] }
clasp-journal = { version = "5.0", features = ["sqlite"] }
clasp-rules = "5.0"
clasp-caps = "5.0"
clasp-crypto = { version = "5.0", features = ["client"] }
```

## Next Steps

- [Router Config](router-config.md): `RouterConfig` struct reference for embedding routers
- [JavaScript API](js-api.md): JavaScript/TypeScript client reference
- [Python API](python-api.md): Python client reference
- [Architecture](../concepts/architecture.md): how the crates fit together
