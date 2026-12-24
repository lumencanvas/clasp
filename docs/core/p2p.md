---
title: P2P & WebRTC
description: Direct peer-to-peer data between clients, with the router carrying the signaling
order: 6
---

# P2P & WebRTC

CLASP clients can open WebRTC DataChannels to each other. The router carries the signaling (offers, answers and ICE candidates); once the channel is open, data goes directly between the two peers and the router never sees it.

| Client | P2P support |
|--------|-------------|
| Rust, `clasp-client` with the `p2p` feature | Built in: peers announce themselves, `connect_to_peer`, `send_p2p`, events, routing modes |
| Rust, `clasp-transport` with the `webrtc` feature | `WebRtcTransport`, the DataChannel layer, for programs that do their own signaling. See [WebRTC transport](../transports/webrtc.md) |
| Browser, `clasp-wasm` with the `p2p` feature | `WasmP2PManager` and `WasmP2PConnection`: announcements and WebRTC setup through the router, `send_reliable` and `send_unreliable` on the link |
| Browser (`@clasp-to/core`) | No P2P API. Use the browser's `RTCPeerConnection` and carry its signaling over CLASP, as the [video example](#video-streaming) does |
| Python | None |

## When to Use P2P vs Relay

| Factor | Relay | P2P |
|--------|-------|-----|
| Latency | Server round-trip | Direct (sub-millisecond on LAN) |
| Throughput | Limited by server bandwidth | Limited only by peer connection |
| Privacy | Data passes through server | Data stays between peers |
| NAT traversal | Server handles it | Requires STUN, sometimes TURN |
| Reliability | Per signal type | Reliable (ordered) or unreliable channel |
| Discovery | Built-in addressing | Peers announce themselves through the router |
| Scale | Thousands of clients | Best for 2-10 peers |

**Use P2P for**: video/audio streaming, large sensor payloads, latency-critical control, private data exchange.

**Use the relay for**: many-to-many broadcast, state persistence, late-joiner sync, NAT-unfriendly networks.

## How Signaling Works

The router is the signaling channel; no separate rendezvous server is involved.

- A P2P client publishes an announcement on `/clasp/p2p/announce` after it connects, and subscribes to that address, so peers learn each other's session ids.
- Offers, answers and ICE candidates are PUBLISHes to `/clasp/p2p/signal/{target session id}`. The router hands each one only to that session, on whichever pod holds it in a cluster, and never to other subscribers of the address.
- With authentication, a peer's token needs to read and write under `/clasp/p2p/` (for example `read:/clasp/p2p/** write:/clasp/p2p/**`).

## Rust

Enable the `p2p` feature of `clasp-client` and give the builder a `P2PConfig`:

```rust
use bytes::Bytes;
use clasp_client::{Clasp, P2PEvent, RoutingMode, SendResult};
use clasp_core::P2PConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let client = Clasp::builder("ws://localhost:7330")
        .name("P2P App")
        .p2p_config(P2PConfig::default())
        .connect()
        .await?;

    client.on_p2p_event(|event| match event {
        P2PEvent::PeerAnnounced { session_id, .. } => println!("peer {session_id} is here"),
        P2PEvent::Connected { peer_session_id } => println!("connected to {peer_session_id}"),
        P2PEvent::Data { peer_session_id, data, reliable } => {
            println!("{} bytes from {peer_session_id} (reliable={reliable})", data.len())
        }
        P2PEvent::ConnectionFailed { peer_session_id, reason } => {
            println!("no P2P link to {peer_session_id}: {reason}")
        }
        P2PEvent::Disconnected { peer_session_id, .. } => println!("{peer_session_id} left"),
    });

    // A session id from a PeerAnnounced event.
    client.connect_to_peer("other-session-id").await?;

    match client.send_p2p("other-session-id", Bytes::from("hello"), true).await? {
        SendResult::P2P => println!("sent directly"),
        SendResult::Relay => println!("sent through the router"),
    }
    Ok(())
}
```

`send_p2p(peer, data, reliable)` sends on the reliable (ordered) or the unreliable channel. `client.is_peer_connected(peer)` says whether a direct link is open.

### Routing Modes and Fallback

`client.set_p2p_routing_mode(mode)` chooses how `send_p2p` reaches a peer:

| Mode | Behavior |
|------|----------|
| `RoutingMode::PreferP2P` (default) | Direct when a link is open; otherwise through the router |
| `RoutingMode::P2POnly` | Direct only; an error when there is no link |
| `RoutingMode::ServerOnly` | Always through the router |

Through the router, the data travels as a signal to the peer's session (`{type: "data", from, data}`), so it reaches that peer alone, in order, and arrives as a `P2PEvent::Data` with `reliable: true`. `send_p2p` returns `SendResult::Relay` once the router has it queued. The `clasp-wasm` P2P manager ignores data signals.

### P2PConfig

| Field | Default | Meaning |
|-------|---------|---------|
| `ice_servers` | Two Google STUN servers | STUN or TURN URLs |
| `turn_servers` | none | `TurnServer { url, username, credential }`. Not passed to WebRTC in 5.0, so it has no effect |
| `connection_timeout_secs` | 30 | How long a connection attempt may take |
| `max_retries` | 3 | Not used in 5.0: a timed out attempt raises `ConnectionFailed` and is not retried |
| `auto_fallback` | `true` | When a direct send fails, send through the router instead of returning the error, and use the router for that peer for the next 60 seconds |

Peers behind symmetric NATs need a TURN server (for example coturn). The Rust client has no way yet to give WebRTC TURN credentials; in the browser, pass them to `RTCPeerConnection`.

## Video Streaming

There are two approaches to video, depending on your topology.

### P2P Video (Direct WebRTC)

For 1:1 or small-group video in the browser, use WebRTC's own media streams with CLASP carrying the signaling. The `examples/js/video-p2p.html` example uses CLASP for the SDP and ICE exchange and the browser's `RTCPeerConnection` for the media:

1. Peers join a room by setting presence at `/video/room/{room}/presence/{session}`
2. When a new peer appears, the lexicographically-higher session creates an SDP offer
3. ICE candidates and SDP answers are exchanged via CLASP events at `/video/room/{room}/signal/{peerId}`
4. Once connected, video flows directly over WebRTC, not through the CLASP relay

```javascript
// Simplified flow (see examples/js/video-p2p.html for full code)
const builder = new ClaspBuilder(url);
builder.name('video-p2p');
builder.reconnect(true);
const client = await builder.connect();

// Announce presence
client.set(`/video/room/${room}/presence/${client.session}`, {
  name: 'my-peer',
  joinedAt: Date.now()
});

// Subscribe to signaling
client.on(`/video/room/${room}/signal/${client.session}`, (data) => {
  // Handle SDP offers, answers, and ICE candidates
  handleSignal(data);
});
```

### Relay Video (Stream Signal)

For broadcast scenarios (one sender, many viewers), use CLASP Stream signals through the relay. The sender encodes video frames with WebCodecs, chunks them, and sends each chunk as a Stream message. Receivers reassemble chunks and decode:

```javascript
// Sender: encode and chunk video frames
const address = `/video/relay/${room}/stream/${client.session}`;

function handleEncodedFrame(chunk, metadata) {
  const data = new Uint8Array(chunk.byteLength);
  chunk.copyTo(data);

  // Split into 16KB chunks for CLASP transport
  const CHUNK_SIZE = 16000;
  const totalChunks = Math.ceil(data.byteLength / CHUNK_SIZE);

  for (let i = 0; i < totalChunks; i++) {
    client.stream(address, {
      seq: frameSeq,
      chunkIndex: i,
      totalChunks,
      frameType: chunk.type,
      timestamp: chunk.timestamp,
      data: data.slice(i * CHUNK_SIZE, (i + 1) * CHUNK_SIZE)
    });
  }
}
```

### Choosing an Approach

| Factor | P2P Video | Relay Video |
|--------|-----------|-------------|
| Topology | 1:1 or small group | 1:many broadcast |
| Latency | Lowest (direct) | Higher (server hop) |
| Codec | WebRTC native (VP8/VP9/H.264) | WebCodecs (manual encode/decode) |
| NAT traversal | Requires STUN/TURN | Relay handles it |
| Bandwidth | Peer uploads to each viewer | Single upload, server fans out |

## Next Steps

- [Signal Types](./signals.md): understand when to use streams vs params vs events
- [Clock Sync & Timing](./timing.md): synchronize actions across peers
- [JavaScript SDK](../sdk/javascript.md): full client API reference
