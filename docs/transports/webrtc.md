---
title: WebRTC
description: Peer-to-peer transport for direct browser-to-browser communication
order: 8
---

# WebRTC Transport

WebRTC DataChannels carry data directly between two CLASP clients, bypassing the relay. Traffic is encrypted with DTLS.

## When to Use WebRTC

- **Browser-to-browser** without routing through a server
- **Lowest possible latency** between two specific peers
- **Reduced server load**: the relay doesn't see the traffic
- **Privacy**: data never touches your infrastructure

WebRTC still needs a signaling mechanism to set up the connection (exchanging offers/answers/ICE candidates). CLASP uses the relay itself for signaling, then the peers communicate directly.

## How It Works

```
NORMAL (through relay):
  Client A ──> clasp-relay ──> Client B

WEBRTC (direct):
  Client A ←─────────────────→ Client B
           (WebRTC DataChannel)

  The relay is only used briefly for signaling (connection setup).
  Once the DataChannel is open, all traffic is peer-to-peer.
```

### Connection Setup

1. Client A creates a WebRTC offer
2. Client A sends the offer to Client B via the relay (signaling)
3. Client B receives the offer, creates an answer
4. Client B sends the answer back via the relay
5. Both sides exchange ICE candidates via the relay
6. Direct DataChannel connection is established
7. All subsequent data flows peer-to-peer

## Rust Transport API

`WebRtcTransport` in `clasp-transport` (feature `webrtc`, not in the defaults) is the DataChannel layer. It does no signaling of its own: you carry the offer, answer and ICE candidates between the two peers, over CLASP or anything else. Most Rust programs want the `clasp-client` `p2p` feature instead, which does the signaling through the router; see [P2P & WebRTC](../core/p2p.md).

```rust
use bytes::Bytes;
use clasp_transport::{WebRtcConfig, WebRtcTransport};

// Peer A: create an offer and send it to peer B.
let (a, offer_sdp) = WebRtcTransport::new_offerer_with_config(WebRtcConfig::default()).await?;
a.on_ice_candidate(|candidate| { /* send to peer B */ });

// Peer B: answer it and send the answer back.
let (b, answer_sdp) = WebRtcTransport::new_answerer(&offer_sdp).await?;
b.on_data(|data, reliable| println!("{} bytes, reliable={reliable}", data.len()));

// Peer A again, with B's answer and candidates.
a.set_remote_answer(&answer_sdp).await?;
// a.add_ice_candidate(&candidate_json).await? for each candidate from B
a.on_connection_ready(|| println!("open"));

a.send_reliable(Bytes::from_static(b"hello")).await?;   // ordered
a.send_unreliable(Bytes::from_static(b"sample")).await?; // best effort
```

`WebRtcConfig` has `ice_servers` (STUN or TURN URLs, with no field for TURN credentials) and `reliable_channel` and `unreliable_channel` (both on by default). `reliable_channel()` and `unreliable_channel()` return a sender and receiver pair with the same traits as every other transport.

## Browser Usage

`@clasp-to/core` has no WebRTC API. In the browser, create an `RTCPeerConnection` yourself and carry its offer, answer and ICE candidates over CLASP; `examples/js/video-p2p.html` does this for video, and [P2P & WebRTC](../core/p2p.md#video-streaming) walks through it.

## ICE Servers (NAT Traversal)

Most devices are behind NATs. ICE servers help peers find a path to each other:

**STUN**: tells each peer its public IP. Works for most home networks:
```javascript
{ urls: 'stun:stun.l.google.com:19302' }
```

**TURN**: relays traffic when direct connection isn't possible (symmetric NATs, strict firewalls). This is a fallback; traffic goes through the TURN server, not peer-to-peer:
```javascript
{
  urls: 'turn:turn.example.com:3478',
  username: 'user',
  credential: 'pass'
}
```

ICE tries paths in order: direct LAN > STUN (public IP) > TURN (relay fallback).

## DataChannel Reliability Modes

In the browser, `RTCPeerConnection.createDataChannel` chooses per channel:

```javascript
const control = pc.createDataChannel('control', { ordered: true });                    // reliable
const samples = pc.createDataChannel('samples', { ordered: false, maxRetransmits: 0 }); // unreliable
const media = pc.createDataChannel('media', { ordered: true, maxRetransmits: 3 });     // partly reliable
```

The Rust transport opens one reliable and one unreliable channel (`send_reliable`, `send_unreliable`).

## Relay and P2P Together

The router keeps shared state and carries the signaling; P2P carries the traffic between two particular peers. The Rust client's routing modes (`PreferP2P`, `P2POnly`, `ServerOnly`) choose whether `send_p2p` goes directly or through the router; see [Routing Modes and Fallback](../core/p2p.md#routing-modes-and-fallback).

## Performance

| Metric | Typical Value |
|--------|---------------|
| Connection setup | 100 ms to 5 s (varies by NAT) |
| Message latency | 1-10ms (LAN), 10-50ms (WAN) |
| Throughput | 10,000+ msg/sec |
| Encryption | DTLS (always on) |

Connection setup is slow compared to other transports because of the ICE negotiation process. Once connected, messages take the direct path.

## Troubleshooting

**Connection fails**: Add more STUN servers. If behind a strict firewall or symmetric NAT, you need a TURN server as fallback. Check that UDP is allowed.

**High latency**: Verify you have a direct connection, not a TURN relay. Check the ICE connection state; "relay" means traffic is going through TURN.

**Works on LAN but not over internet**: You likely need a TURN server. STUN alone doesn't work with all NAT types.

## See Also

- [WebSocket Transport](websocket.md): simpler setup, goes through relay
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP
- [P2P & WebRTC](../core/p2p.md): conceptual overview of P2P in CLASP
