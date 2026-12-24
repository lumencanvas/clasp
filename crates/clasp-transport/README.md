# clasp-transport

Transport layer implementations for CLASP (Creative Low-Latency Application Streaming Protocol).

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Supported Transports

| Transport | Feature Flag | Description |
|-----------|--------------|-------------|
| **WebSocket** | `websocket` (default), `websocket-tls` for `wss://` servers | Primary transport for browser and server communication |
| **QUIC** | `quic` (default) | Low-latency UDP-based transport with TLS 1.3 |
| **TCP** | `tcp` (default) | Reliable streaming transport |
| **UDP** | `udp` (default) | Lightweight datagram transport for LAN |
| **WebRTC** | `webrtc` | P2P data channels with NAT traversal |
| **BLE** | `ble` | Bluetooth Low Energy GATT service |
| **Serial** | `serial` | Hardware serial port communication |
| **WebSocket (browser)** | `wasm` | Client WebSocket for `wasm32` builds, on web-sys |

## Usage

A transport carries encoded frames. `connect` returns its two halves; `clasp-core` encodes and decodes what goes through them. (For an app, `clasp-client` does all of this.)

```rust,no_run
use clasp_core::{codec, HelloMessage, Message};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let (sender, mut receiver) = WebSocketTransport::connect("ws://localhost:7330").await?;

    let hello = Message::Hello(HelloMessage {
        version: clasp_core::PROTOCOL_VERSION,
        name: "my-app".into(),
        features: vec!["param".into()],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello)?).await?;

    while let Some(event) = receiver.recv().await {
        match event {
            TransportEvent::Data(bytes) => {
                let (message, _frame) = codec::decode(&bytes)?;
                println!("Received: {message:?}");
            }
            TransportEvent::Disconnected { reason } => {
                println!("Disconnected: {reason:?}");
                break;
            }
            _ => {}
        }
    }
    Ok(())
}
```

## Features

- Async/await with Tokio
- The same `TransportSender` and `TransportReceiver` traits for every transport; `TransportServer` for the WebSocket and TCP servers
- Bounded send queues on WebSocket and QUIC, with a drop policy for each message (`try_send_classified`)
- TLS for QUIC, and for WebSocket with `websocket-tls`

## Documentation

Full documentation: [docs.clasp.to/transports](https://docs.clasp.to/transports).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
