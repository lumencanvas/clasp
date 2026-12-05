# clasp-router

Message router and server for CLASP (Creative Low-Latency Application Streaming Protocol).

## Features

- **Message Routing** - Route messages between connected clients
- **Pattern Matching** - Wildcard subscriptions with `*` and `**`
- **State Management** - Parameter state with revision tracking
- **Session Management** - Track client connections and subscriptions
- **Multiple Transports** - WebSocket, QUIC, TCP
- **Protocol Adapters** - Accept MQTT and OSC clients directly (optional features)
- **Rate Limiting** - Configurable per-client message rate limits
- **Gesture Coalescing** - Reduce bandwidth for high-frequency gesture streams

## Installation

```toml
[dependencies]
clasp-router = "4.5"

# Optional: Enable protocol adapters
clasp-router = { version = "4.5", features = ["mqtt-server", "osc-server"] }
```

The cluster features (`nats`, `defra-state`), event replay, token recheck and
the idle-session behavior described below are newer than clasp-router 4.5.0 on
crates.io. Until the next release, take the crate from the repository:

```toml
[dependencies]
clasp-router = { git = "https://github.com/lumencanvas/clasp" }
```

## Feature Flags

| Feature | Description |
|---------|-------------|
| `websocket` | WebSocket transport (default) |
| `quic` | QUIC transport with built-in TLS |
| `tcp` | Raw TCP transport |
| `mqtt-server` | Accept MQTT clients directly |
| `mqtts` | MQTT over TLS (includes `mqtt-server`) |
| `osc-server` | Accept OSC clients via UDP |
| `journal` | State persistence and replay via `clasp-journal` |
| `rules` | Server-side automation via `clasp-rules` |
| `federation` | Accept inbound federation peers |
| `metrics` | Prometheus-compatible instrumentation via `metrics` crate |
| `nats` | Cross-pod signal bus over NATS, and the JetStream event log |
| `defra-state` | Durable parameter state in DefraDB |
| `wasm` | Client-only WASM build |
| `full` | `websocket`, `quic`, `tcp`, `mqtt-server` and `osc-server`; not the other features |

## Basic Usage

```rust
use clasp_router::{Router, RouterConfig};
use clasp_core::SecurityMode;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let router = Router::new(RouterConfig {
        name: "My Router".into(),
        max_sessions: 100,
        session_timeout: 60,
        features: vec!["param".into(), "event".into()],
        security_mode: SecurityMode::Open,
        max_messages_per_second: 1000,
        rate_limiting_enabled: true,
        ..Default::default()
    });

    // Serve on WebSocket
    router.serve_websocket("0.0.0.0:7330").await?;
    Ok(())
}
```

## Multi-Protocol Server

Serve multiple protocols simultaneously with shared state:

```rust
use clasp_router::{Router, RouterConfig, MultiProtocolConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let router = Router::new(RouterConfig::default());

    let config = MultiProtocolConfig {
        websocket_addr: Some("0.0.0.0:7330".into()),
        #[cfg(feature = "mqtt-server")]
        mqtt: Some(clasp_router::MqttServerConfig {
            bind_addr: "0.0.0.0:1883".into(),
            namespace: "/mqtt".into(),
            ..Default::default()
        }),
        #[cfg(feature = "osc-server")]
        osc: Some(clasp_router::OscServerConfig {
            bind_addr: "0.0.0.0:8000".into(),
            namespace: "/osc".into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    // All protocols share the same router state
    router.serve_all(config).await?;
    Ok(())
}
```

## Protocol Adapters

### MQTT Server Adapter

Accept MQTT clients directly without an external broker:

```rust
use clasp_router::MqttServerConfig;

let mqtt_config = MqttServerConfig {
    bind_addr: "0.0.0.0:1883".into(),
    namespace: "/mqtt".into(),      // MQTT topic "sensors/temp" -> CLASP "/mqtt/sensors/temp"
    require_auth: false,
    max_clients: 100,
    session_timeout_secs: 300,
    ..Default::default()
};
```

MQTT to CLASP mapping:

| MQTT | CLASP |
|------|-------|
| CONNECT | Hello -> Session |
| SUBSCRIBE `sensors/#` | Subscribe `/mqtt/sensors/**` |
| PUBLISH `sensors/temp` | Set `/mqtt/sensors/temp` |
| QoS 0 | Fire-and-forget |
| QoS 1 | With acknowledgment |

### OSC Server Adapter

Accept OSC clients via UDP with automatic session tracking:

```rust
use clasp_router::OscServerConfig;

let osc_config = OscServerConfig {
    bind_addr: "0.0.0.0:8000".into(),
    namespace: "/osc".into(),       // OSC "/synth/volume" -> CLASP "/osc/synth/volume"
    session_timeout_secs: 30,       // Sessions expire after 30s of inactivity
    auto_subscribe: false,
    ..Default::default()
};
```

## Configuration Reference

### RouterConfig

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | String | "Clasp Router" | Server name shown to clients |
| `max_sessions` | usize | 100 | Maximum concurrent connections |
| `session_timeout` | u64 | 300 | Idle time in seconds before the router checks a session is alive (0 = never). See [Idle sessions](#idle-sessions) |
| `security_mode` | SecurityMode | Open | Authentication mode |
| `max_subscriptions_per_session` | usize | 1000 | Not read by the router. The subscription limit is fixed at 1000 per session; past it a SUBSCRIBE gets ERROR 429 |
| `gesture_coalescing` | bool | true | Enable gesture move coalescing |
| `gesture_coalesce_interval_ms` | u64 | 16 | Coalesce interval (16ms = 60fps) |
| `max_messages_per_second` | u32 | 1000 | Rate limit per client (0 = unlimited) |
| `rate_limiting_enabled` | bool | true | Enable rate limiting |
| `state_config` | RouterStateConfig | Default (1h TTL) | State store configuration |

### Idle sessions

A session is idle when nothing has been sent or received on it for
`session_timeout` seconds (default 300). The router does not disconnect an
idle session outright, because a client that is only quiet (a sensor that
publishes every ten minutes, for example) is still a working client. Instead
the idle sweep sends the session a CLASP `PING` and, on a WebSocket
connection, a WebSocket ping as well. Anything that comes back keeps the
session and its subscriptions: a `PONG`, any other CLASP message, or the
WebSocket pong. A session that is still silent at the next sweep receives
`ERROR 502` and its connection is closed, so the client knows to reconnect.

Every WebSocket stack answers a WebSocket ping by itself, so a WebSocket client
that ignores the CLASP `PING`, including older clients, stays connected through
long quiet periods. Clients on other transports must answer `PING` with `PONG`;
the Rust and JavaScript clients in this repository do. Traffic from MQTT and
OSC clients counts as activity for their sessions.

The sweep runs every `session_timeout / 4` seconds and no more often than
every 10 seconds, so a dead connection is closed between one and two sweep
intervals after it passes the timeout. `0` turns the sweep off.

### State Configuration (TTL)

Parameters and signals can be configured to expire after a time-to-live period:

```rust
use clasp_router::{RouterConfig, RouterStateConfig};
use std::time::Duration;

let config = RouterConfig {
    state_config: RouterStateConfig {
        param_config: clasp_core::state::StateStoreConfig {
            max_params: Some(100_000),
            param_ttl: Some(Duration::from_secs(3600)), // 1 hour
            eviction: clasp_core::state::EvictionStrategy::Lru,
        },
        signal_ttl: Some(Duration::from_secs(3600)), // 1 hour
        max_signals: Some(100_000),
    },
    ..Default::default()
};

// Or use unlimited (no expiration):
let unlimited_config = RouterConfig {
    state_config: RouterStateConfig::unlimited(),
    ..Default::default()
};
```

### Rate Limiting

Rate limiting prevents clients from overwhelming the router:

```rust
let config = RouterConfig {
    rate_limiting_enabled: true,
    max_messages_per_second: 500,  // 500 msg/s per client
    ..Default::default()
};
```

When a client exceeds the rate limit, each excess message is dropped and answered with ERROR 429, and a warning is logged. The connection stays open.

### Buffer Overflow Notifications

When a client's receive buffer fills and messages are dropped, the router sends an ERROR 503 notification after 100 drops within 10 seconds. This helps slow clients detect they're missing messages. Notifications are rate-limited to 1 per 10 seconds per session.

## Journal Integration

Enable state persistence with the `journal` feature. The router records all SET and PUBLISH operations to an append-only journal for crash recovery and replay:

```rust
use clasp_journal::SqliteJournal;
use std::sync::Arc;

let journal = Arc::new(SqliteJournal::new("state.db")?);
let router = Router::new(config).with_journal(journal);
```

On restart, state can be replayed from the journal. Clients can request replay of missed messages using the Replay handler.

## Rules Engine

Enable server-side automation with the `rules` feature. Rules are evaluated after state changes:

```rust
use clasp_rules::{Rule, Trigger, RuleAction, RulesEngine};
```

The router evaluates matching rules on each SET/PUBLISH, executing actions like setting values, publishing events, or copying values with transforms. See [`clasp-rules`](../clasp-rules/) for rule definition syntax.

## Federation

Enable router-to-router state sharing with the `federation` feature. The router accepts inbound federation peers that advertise `"federation"` in their HELLO features.

Federation operations handled by the router:

| Operation | Description |
|-----------|-------------|
| `DeclareNamespaces` | Peer declares owned namespace patterns, router auto-subscribes |
| `RequestSync` | Peer requests state snapshot for a pattern range |
| `RevisionVector` | Peer exchanges revision vectors for delta sync |
| `SyncComplete` | Marks sync as complete |

**Security:** In authenticated mode, federation peers must have scopes covering their declared namespaces. `RequestSync` and `RevisionVector` are validated against declared namespaces (peers cannot request data outside their declared scope). Resource limits prevent exhaustion: max 1,000 patterns per peer, max 10,000 entries per revision vector.

Non-federation sessions that attempt `FederationSync` receive a 403 error.

## Architecture

```
                    ┌─────────────────────────────────────────────────┐
                    │                  CLASP Router                   │
                    │  ┌─────────────────────────────────────────┐    │
                    │  │              Shared State                │    │
                    │  │   sessions | subscriptions | state       │    │
                    │  └──────┬──────────────┬──────────────┬────┘    │
                    │         │              │              │         │
                    │  ┌──────▼──────┐ ┌─────▼─────┐ ┌─────▼─────┐  │
                    │  │   Journal   │ │   Rules   │ │ Federation│  │
                    │  │ (optional)  │ │ (optional)│ │ (optional)│  │
                    │  └─────────────┘ └───────────┘ └─────┬─────┘  │
                    │                                      │         │
                    │        ▲           ▲           ▲      │         │
                    │        │           │           │      ▼         │
                    │  ┌─────┴───┐ ┌─────┴───┐ ┌─────┴───┐ ┌──────┐  │
                    │  │WebSocket│ │  MQTT   │ │   OSC   │ │ Peer │  │
                    │  │ :7330   │ │  :1883  │ │  :8000  │ │Router│  │
                    │  └─────────┘ └─────────┘ └─────────┘ └──────┘  │
                    └─────────────────────────────────────────────────┘
```

All protocol adapters and federation peers share the same router state, enabling cross-protocol and cross-site communication.

## Performance

| Metric | Value |
|--------|-------|
| E2E throughput | 173k msg/s |
| Fanout 100 subs | 175k deliveries/s |
| Events (no state) | 259k msg/s |
| Late-joiner replay | Yes (chunked snapshots) |

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
