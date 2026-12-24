---
title: Transports
description: Reference for every transport CLASP supports
order: 1
---

# Transport Reference

This section covers each transport in detail: configuration, code examples, performance characteristics, and troubleshooting. For the conceptual overview of how transports fit into CLASP, see [Core Concepts: Transports](../core/transports.md).

## Quick Recap

A **transport** is the wire (or radio wave) that carries CLASP binary frames between two endpoints. Every transport uses the exact same frame format. Swap the transport, nothing else changes.

**What `clasp-relay` serves:**

| Listener | Flag | Notes |
|---|---|---|
| WebSocket | `--ws-port` (on by default, 7330) | What every client library uses. `--ws-tls` with `--cert` and `--key` makes it `wss://` |
| QUIC | `--quic-port` | Needs `--cert` and `--key`. No client library connects over it; see [QUIC](quic.md) |
| MQTT | `--mqtt-port` | Not a CLASP transport: MQTT clients, translated. See [MQTT](../protocols/mqtt.md) |
| OSC | `--osc-port` | Not a CLASP transport: OSC over UDP, translated, without authentication. See [OSC](../protocols/osc.md) |

The relay does not listen on TCP, UDP, serial, BLE or WebRTC. Those are in the `clasp-transport` Rust crate, for programs of your own: one that forwards to the relay over WebSocket, or one that embeds `clasp-router`. WebRTC runs between two clients, with the relay carrying only the connection setup.

**QoS is a label.** A frame carries a QoS value (fire, confirm or commit), but the router does not act on it: it adds no retry and no deduplication. What is reliable is the transport, so a message sent over WebSocket arrives in order unless the connection breaks or a slow client's queue is full.

## At a Glance

| Transport | Protocol | Reliable | Ordered | Browser | Default Feature |
|-----------|----------|----------|---------|---------|-----------------|
| [WebSocket](websocket.md) | TCP | Yes | Yes | Yes | Yes |
| [QUIC](quic.md) | UDP | Yes | Per-stream | No | Yes |
| [TCP](tcp.md) | TCP | Yes | Yes | No | Yes |
| [UDP](udp.md) | UDP | No | No | No | Yes |
| [Serial](serial.md) | UART | App-level | Yes | No | No |
| [BLE](ble.md) | Bluetooth | Configurable | Yes | No | No |
| [WebRTC](webrtc.md) | UDP (DTLS) | Configurable | Configurable | Yes | No |

## How They Reach the Relay

```
DIRECT (built into relay):
  Browser ──[WebSocket]──> clasp-relay :7330
  Native  ──[QUIC]──────> clasp-relay :7331  (your own Rust code)

VIA INTERMEDIATE (client process bridges two transports):
  ESP32 ──[BLE]──> Laptop ──[WebSocket]──> clasp-relay
  Arduino ──[Serial]──> RPi ──[WebSocket]──> clasp-relay
  Sensors ──[UDP]──> Server ──[WebSocket]──> clasp-relay

EMBED clasp-router (your own binary accepts connections):
  Server A ──[TCP]──> Your binary (embeds clasp-router)

PEER-TO-PEER (no relay needed):
  Browser A ──[WebRTC DataChannel]──> Browser B
```

## The Shared Trait

Every transport in the `clasp-transport` crate implements the same traits. This is what makes them interchangeable. Abridged (the traits use `async_trait`, and `TransportSender` has more methods with defaults):

```rust
pub trait TransportSender: Send + Sync {
    async fn send(&self, data: Bytes) -> Result<()>;
    fn try_send(&self, data: Bytes) -> Result<()>;
    fn is_connected(&self) -> bool;
    async fn close(&self) -> Result<()>;
}

pub trait TransportReceiver: Send {
    async fn recv(&mut self) -> Option<TransportEvent>;
}
```

`TransportEvent` is one of:
- `Data(Bytes)`: a CLASP binary frame arrived
- `Connected`: connection established
- `Disconnected { reason }`: connection lost
- `Error(String)`: transport-level error

The WebSocket and TCP servers also implement `TransportServer`, which `Router::serve_on` takes:

```rust
pub trait TransportServer: Send + Sync {
    async fn accept(&mut self) -> Result<(Self::Sender, Self::Receiver, SocketAddr)>;
}
```

## Cargo Feature Flags

The `clasp-transport` crate gates each transport behind a feature flag:

```toml
# Default features (included automatically)
default = ["websocket", "tcp", "udp", "quic"]

# Optional features (must be explicitly enabled)
# serial, ble, webrtc, websocket-tls (wss:// server), metrics

# Enable everything
full = ["websocket", "tcp", "udp", "quic", "serial", "ble", "webrtc"]
```

```bash
# Enable just serial and BLE
cargo build --features serial,ble

# Enable everything
cargo build --features full
```

Note: `wasm-websocket` is a separate feature for browser/WASM targets that uses the browser's native WebSocket API instead of `tokio-tungstenite`.

## Choosing a Transport

**Start with WebSocket.** It works everywhere: browsers, Node.js, Python, Rust, behind proxies, through firewalls. It's the default for the relay and every SDK.

Switch to something else when you have a specific need:

- **QUIC**: you write both ends in Rust and need UDP with TLS; read [its limits](quic.md) first
- **TCP**: you're embedding `clasp-router` in your own server binary for LAN use
- **UDP**: you have LAN devices that send datagrams and can tolerate loss (sensors, real-time control)
- **Serial**: you have a microcontroller or hardware device connected over USB/UART
- **BLE**: you have battery-powered wireless devices (wearables, sensors, controllers)
- **WebRTC**: you want direct browser-to-browser communication without routing through a server
