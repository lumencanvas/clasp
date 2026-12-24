---
title: UDP
description: Raw datagrams for fire-and-forget data, outside the relay
order: 5
---

# UDP Transport

The UDP transport sends CLASP frames as raw datagrams. There is no connection, no retransmission, no ordering and no encryption: a lost packet is gone.

## Important: The Relay Does Not Listen on UDP

`clasp-relay` takes CLASP over WebSocket and, with `--quic-port`, QUIC. (Its `--osc-port` is UDP, but speaks OSC, not CLASP.) The router crate has no UDP server either: `UdpTransport` only moves datagrams, and what they mean is up to your program.

To get readings from UDP senders into a relay, run a small program next to them that receives the datagrams and writes to the relay with a CLASP client:

```rust
use clasp_client::Clasp;
use clasp_transport::{TransportEvent, UdpTransport};

let relay = Clasp::connect_to("ws://localhost:7330").await?;
let udp = UdpTransport::bind("0.0.0.0:7341").await?;
let mut receiver = udp.start_receiver();

while let Some((event, from)) = receiver.recv_from().await {
    if let TransportEvent::Data(datagram) = event {
        // Read the datagram in whatever format your devices send.
        let value = parse_reading(&datagram)?;
        relay.set(&format!("/sensors/{}", from.ip()), value).await?;
    }
}
```

Anyone who can reach the UDP port can send to it. Keep it on a trusted network and check what you receive.

## When to Use UDP

- High-frequency sensor data where only the latest reading matters
- A LAN where packet loss is rare

## When NOT to Use UDP

- Messages that must arrive (use WebSocket)
- Anything across the internet, or anything secret
- Browser clients (browsers cannot send raw UDP)

## Rust Transport API

### Point-to-Point

```rust
use clasp_transport::{TransportSender, UdpTransport};

let udp = UdpTransport::bind("0.0.0.0:0").await?;          // any local port
let sender = udp.sender_to("192.168.1.100:7341".parse()?);
sender.send(clasp_frame).await?;
```

### Broadcast

```rust
use clasp_transport::udp::UdpBroadcast;

let broadcast = UdpBroadcast::new(7341).await?;             // port to send to
broadcast.broadcast(&data).await?;                          // to 255.255.255.255
```

There is no multicast API.

## Message Format

One datagram carries one CLASP frame. Keep frames under about 1400 bytes, to stay within a typical MTU. The hard UDP limit is 65,507 bytes, but a fragmented datagram is lost when any fragment is.

## Reliability: There Is None

UDP does not guarantee delivery, order or uniqueness, and CLASP adds nothing on top. The QoS value in a frame (fire, confirm, commit) is a label: it does not make the sender, the router or the receiver retry a message or drop a duplicate. Messages that must arrive belong on WebSocket.

For most UDP uses (sensors, real-time control) this is fine: the next reading replaces the last one.

## Troubleshooting

**No data received**: UDP fails silently. Check the destination address and port, firewall rules, and, for broadcast, that both sides are on the same subnet.

**Missing messages**: Expected with UDP. High loss on a LAN points to congestion, buffer overflows or MTU issues.

**Large messages not arriving**: Keep payloads under about 1400 bytes.

## See Also

- [WebSocket Transport](websocket.md): reliable and works everywhere
- [TCP Transport](tcp.md): for programs that embed the router on a LAN
- [Core Concepts: Transports](../core/transports.md): how transports fit into CLASP
