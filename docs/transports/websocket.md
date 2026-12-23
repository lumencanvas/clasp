---
title: WebSocket
description: The default transport, reliable, bidirectional, works everywhere
order: 2
---

# WebSocket Transport

WebSocket is the default transport for CLASP. The relay listens on it unless `--no-websocket` is given, and every client library uses it.

## Why WebSocket is the Default

- Works in every browser
- Works behind proxies and firewalls (HTTP upgrade)
- Reliable and ordered delivery
- TLS support (`wss://`)
- Every language has mature WebSocket libraries

Unless you have a specific reason to use something else, use WebSocket.

## Connection URLs

```
ws://host:7330      # Unencrypted (dev/LAN)
wss://host:7330     # TLS-encrypted (production)
```

## Connecting

### JavaScript

```javascript
import { ClaspBuilder } from '@clasp-to/core'

const client = await new ClaspBuilder('ws://localhost:7330').connect()
```

### Rust

```rust
use clasp_client::Clasp;

let client = Clasp::connect_to("ws://localhost:7330").await?;
```

### Python

```python
from clasp import ClaspBuilder

client = await ClaspBuilder("ws://localhost:7330").connect()
```

## Relay Configuration

The relay listens on WebSocket by default on port 7330:

```bash
clasp-relay                           # ws://0.0.0.0:7330
clasp-relay --ws-port 8080            # ws://0.0.0.0:8080
clasp-relay --host 127.0.0.1          # localhost only
```

### With TLS

```bash
clasp-relay \
  --ws-tls \
  --cert /etc/certs/relay.crt \
  --key /etc/certs/relay.key
```

Clients then connect with `wss://`. All three flags are needed: without `--ws-tls` the port serves plaintext. A reverse proxy can end TLS instead ([below](#proxy-configuration)). With `--ws-tls`, an HTTPS health probe of this port gets an empty reply while a plain HTTP one gets 200; point load balancers at `--health-port`. See [TLS Setup](../auth/tls.md).

## How It Works

1. Client opens a TCP connection to the relay
2. HTTP upgrade handshake promotes it to a WebSocket connection
3. CLASP binary frames are sent as WebSocket binary messages (not text)
4. A session idle for `--session-timeout` gets a CLASP PING and a WebSocket ping, and is closed if neither is answered
5. Either side can close gracefully

```
┌────────────────────────────────┐
│ WebSocket Binary Frame         │
│ ┌────────────────────────────┐ │
│ │ CLASP Binary Frame         │ │
│ │ (same format regardless    │ │
│ │  of transport)             │ │
│ └────────────────────────────┘ │
└────────────────────────────────┘
```

One CLASP frame per WebSocket message. No additional framing needed: WebSocket handles message boundaries.

## Rust Transport API

```rust
use clasp_transport::{Transport, TransportServer, WebSocketServer, WebSocketTransport};

// Client side
let (sender, receiver) = <WebSocketTransport as Transport>::connect("ws://localhost:7330").await?;

// Server side
let mut server = WebSocketServer::bind("0.0.0.0:7330").await?;
loop {
    let (sender, receiver, addr) = server.accept().await?;
    tokio::spawn(handle_client(sender, receiver, addr));
}
```

## WASM (Browser)

In browser/WASM environments, use the `wasm-websocket` feature flag instead of `websocket`. This uses the browser's native `WebSocket` API under the hood:

```rust
use clasp_transport::{Transport, WasmWebSocketTransport};

let (sender, receiver) = WasmWebSocketTransport::connect("ws://localhost:7330").await?;
```

The API is the same `TransportSender`/`TransportReceiver` trait: your application code doesn't change.

## Proxy Configuration

### nginx

```nginx
location / {
    proxy_pass http://localhost:7330;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_read_timeout 3600s;
}
```

### Caddy

```
clasp.example.com {
    reverse_proxy localhost:7330
}
```

Caddy handles WebSocket upgrade automatically.

## Performance

| Metric | Typical Value |
|--------|---------------|
| Connection setup | 5-20ms (local), 50-200ms (remote) |
| Message latency | 1-5ms (local) |
| Throughput | 50,000+ msg/sec per connection |
| Memory per connection | ~10KB |

## Message Size Limits

Every CLASP message travels in one WebSocket message, and a CLASP frame is at most 65,547 bytes (a payload of at most 65,535 bytes, its length field is a u16, and a header of at most 12). The relay caps WebSocket messages and frames at that size (it was 16 MiB before 5.0), which bounds what one inbound message can make the relay buffer. The `clasp-relay` binary always uses these defaults; it has no flag to change them.

Code that embeds the router can set other limits through `WebSocketConfig` in `clasp-transport`:

- `max_message_size`: maximum size of a reassembled message
- `max_frame_size`: maximum size of a single frame

```rust
use clasp_transport::{WebSocketConfig, WebSocketServer};

let server = WebSocketServer::bind("0.0.0.0:7330")
    .await?
    .with_config(WebSocketConfig {
        max_message_size: 1024 * 1024,
        max_frame_size: 1024 * 1024,
        ..Default::default()
    });
router.serve_on(server).await?;
```

A message larger than the limit is rejected at the protocol layer and the connection is closed with an error, rather than failing silently. Raising the limit does not allow larger CLASP messages.

## Slow and Stalled Peers

What the server queues for one peer is bounded:

- `max_queued_bytes` (1 MiB) and `channel_buffer_size` (256 messages): past either, parameters, streams and events follow their drop policy (see [Backpressure and limits](../deployment/scaling.md#backpressure-and-limits)). On `clasp-relay` these are `--max-queued-bytes` and `--max-queued-messages`.
- `max_reliable_bytes` (8 MiB, or `max_queued_bytes` on the relay if that is larger): replies, snapshots and errors are never dropped, but a reliable message that would take the queue past this closes the connection. A peer that far behind is not reading.
- `write_timeout` (30 s): a write to the socket that makes no progress for this long closes the connection.
- `handshake_timeout` (10 s) and `max_pending_handshakes` (1024): a connection must finish its WebSocket upgrade within the deadline, and at most this many upgrades run at once. A connection that opens and sends nothing holds up no one else.

`TCP_NODELAY` is set on every connection so small messages are sent without Nagle delay.

## Troubleshooting

**Connection refused**: Relay isn't running, or wrong port. Check `clasp-relay` is listening on the expected port.

**Connection closed with a size error.** The message exceeded `max_message_size`, which no CLASP client produces. On `clasp-relay` the limit is fixed at one CLASP frame (65,547 bytes); only an embedded router can change it.

**Connection closed immediately**: TLS mismatch. If relay has TLS enabled, client must use `wss://`. If not, use `ws://`.

**Behind a proxy, connection drops after 60s**: Proxy is timing out idle connections. Increase the read timeout (`proxy_read_timeout` in nginx). The relay pings a session only once it has been idle for `--session-timeout` (300 s by default).

**CORS errors in browser**: These come from the auth API, not from WebSocket. Set `--cors-origin` on the relay to your frontend's origin.

## See Also

- [QUIC Transport](quic.md): the relay's other CLASP listener, for Rust programs
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP
