---
title: Router Config
description: RouterConfig reference for embedding CLASP in Rust applications
order: 7
---

# Router Config

Reference for the `RouterConfig` struct and `Router` type used when embedding a CLASP router directly in a Rust application. For the relay server CLI (which wraps the router with flags, auth and cluster backends), see [Relay CLI Reference](relay-cli.md).

## RouterConfig Fields

`RouterConfig::default()` gives the values below. Build one with a struct literal ending in `..Default::default()`, or with `RouterConfigBuilder`.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | `String` | `"Clasp Router"` | Router name, sent in WELCOME |
| `features` | `Vec<String>` | `param`, `event`, `stream`, `timeline`, `gesture` | Features advertised to clients |
| `max_sessions` | `usize` | `100` | Maximum concurrent sessions. `0` means unlimited. A connection past the limit is closed before its handshake |
| `session_timeout` | `u64` | `300` | Idle timeout in seconds (`0` disables it). A quiet session gets a CLASP PING and a WebSocket ping, and is closed with ERROR 502 if neither is answered by the next sweep |
| `security_mode` | `SecurityMode` | `Open` | `Open` or `Authenticated` |
| `max_subscriptions_per_session` | `usize` | `1000` | Maximum subscriptions per session. `0` means unlimited. A SUBSCRIBE past the limit gets ERROR 429 |
| `gesture_coalescing` | `bool` | `true` | Coalesce rapid gesture moves |
| `gesture_coalesce_interval_ms` | `u64` | `16` | Interval between coalesced gesture moves |
| `max_messages_per_second` | `u32` | `1000` | Sustained operations per second per session, enforced when `rate_limiting_enabled` is set. A BUNDLE counts each message it carries; MQTT and OSC clients are held to it too. Past it messages are dropped and the client gets one ERROR 429 |
| `rate_limit_burst` | `u32` | `0` | Operations a session may send at once above the sustained rate. `0` means twice the rate |
| `rate_limiting_enabled` | `bool` | `true` | Enforce `max_messages_per_second` |
| `state_config` | `RouterStateConfig` | 10,000 params, 128 MiB of params, 1 hour TTL, LRU eviction from the largest namespace; 10,000 signals, 1 hour TTL | Limits of the parameter and signal stores |

The `clasp-relay` binary sets its own values from its flags (for example `--max-sessions` defaults to 1000 there, and `--rate-limit` and `--rate-burst` set the rate limit).

## RouterConfigBuilder

```rust
use clasp_core::SecurityMode;
use clasp_router::{Router, RouterConfigBuilder};

let config = RouterConfigBuilder::new()
    .name("Stage Controller")
    .max_sessions(50)
    .session_timeout(60)
    .security_mode(SecurityMode::Authenticated)
    .max_subscriptions_per_session(100)
    .gesture_coalescing(true)
    .gesture_coalesce_interval_ms(8)
    .max_messages_per_second(500)
    .rate_limiting_enabled(true)
    .build();

let router = Router::new(config);
```

| Method | Parameter | Sets |
|---|---|---|
| `name()` | `impl Into<String>` | `name` |
| `max_sessions()` | `usize` | `max_sessions` |
| `session_timeout()` | `u64` | `session_timeout` |
| `security_mode()` | `SecurityMode` | `security_mode` |
| `max_subscriptions_per_session()` | `usize` | `max_subscriptions_per_session` |
| `gesture_coalescing()` | `bool` | `gesture_coalescing` |
| `gesture_coalesce_interval_ms()` | `u64` | `gesture_coalesce_interval_ms` |
| `max_messages_per_second()` | `u32` | `max_messages_per_second` |
| `rate_limiting_enabled()` | `bool` | `rate_limiting_enabled` |
| `rate_limit_burst()` | `u32` | `rate_limit_burst` |
| `build()` | | returns the `RouterConfig` |

## SecurityMode

| Variant | Description |
|---|---|
| `Open` | No token needed. Sessions without a token may read and write everything. |
| `Authenticated` | HELLO must carry a token the router's validator accepts; the token's scopes limit what the session may read, write and subscribe to. Set the validator with `with_validator` (for example a `CpskValidator`). |

## Router Methods

### Construction and extension

| Method | Description |
|---|---|
| `Router::new(config)` | Create a router |
| `with_validator(v)` / `set_validator(v)` | Token validator (`TokenValidator`), used in `Authenticated` mode |
| `set_write_validator(v)` | A `WriteValidator`: `validate_write(address, value, session, state)` returns `Err(message)` to refuse a write |
| `set_snapshot_filter(f)` | A `SnapshotFilter`: `filter_snapshot(params, session, state)` returns what a session may see. It applies to every value the router sends, live SETs and PUBLISHes included, not only snapshots; `classify(address)` (default `PerRecipient`) lets a fan-out skip the per-recipient call |
| `with_transforms(t)` | A `SignalTransform` applied to every param write: a SET, a SET inside a BUNDLE, an MQTT PUBLISH and an OSC message |
| `with_journal(j)` | An `Arc<dyn Journal>` that records state changes (`journal` feature) |
| `with_rules(engine)` | A rules engine (`rules` feature) |
| `with_event_log(log)` | An event log for resumable subscriptions |
| `with_signal_bus(...)`, `with_presence(...)`, `with_pod_id(...)` | Cluster backends; see [Cluster](../deployment/cluster.md) |
| `with_token_recheck(interval)` | Recheck token expiry and revocation on open sessions |

### Serving

| Method | Description |
|---|---|
| `serve_websocket(addr)` | Listen for WebSocket connections (`websocket` feature) |
| `serve_websocket_with(addr, config)` | The same with a `WebSocketConfig` (queue bounds, timeouts, frame limits) |
| `serve_websocket_tls(addr, tls)`, `serve_websocket_tls_with(addr, tls, config)` | WebSocket over TLS (`wss://`) with a rustls `ServerConfig` (`websocket-tls` feature) |
| `serve(addr)` | Same as `serve_websocket` |
| `serve_quic(addr, cert_der, key_der)` | Listen for QUIC connections (`quic` feature) |
| `serve_on(server)` | Serve any `TransportServer` |
| `serve_multi(transports)` | Serve several `TransportConfig` listeners at once |
| `serve_all(config)` | Serve a `MultiProtocolConfig` (transports plus MQTT and OSC adapters) |
| `stop()` | Stop serving and close sessions |
| `wait_stopped(timeout)` | After `stop()`, wait up to `timeout` for the background tasks to finish their work on the way out (the param buckets' last write-back, a cluster pod's leaving beat). Returns `true` if they all did. |

### Inspection

| Method | Description |
|---|---|
| `state()` | The router's `RouterState` |
| `session_count()` | Open sessions |
| `subscription_count()` | Subscriptions across all sessions |
| `security_mode()` | The configured `SecurityMode` |

## Example

A minimal embedded router:

```rust
use clasp_router::{Router, RouterConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let router = Router::new(RouterConfig {
        name: "My Router".into(),
        max_sessions: 500,
        ..Default::default()
    });
    router.serve_websocket("0.0.0.0:7330").await?;
    Ok(())
}
```

A router that only lets a session write under its own namespace:

```rust
use clasp_core::Value;
use clasp_router::{Router, RouterConfig, RouterState, Session, WriteValidator};

struct OwnNamespace;

impl WriteValidator for OwnNamespace {
    fn validate_write(
        &self,
        address: &str,
        _value: &Value,
        session: &Session,
        _state: &RouterState,
    ) -> Result<(), String> {
        if address.starts_with(&format!("/clients/{}/", session.id)) {
            Ok(())
        } else {
            Err("write outside your namespace".into())
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut router = Router::new(RouterConfig::default());
    router.set_write_validator(OwnNamespace);
    router.serve_websocket("0.0.0.0:7330").await?;
    Ok(())
}
```

## Next Steps

- [Relay CLI Reference](relay-cli.md): the `clasp-relay` binary, which sets this config from flags
- [Rules Schema](rules-schema.md): JSON schema for the rules engine
- [Architecture](../concepts/architecture.md): how the router fits into the CLASP system
