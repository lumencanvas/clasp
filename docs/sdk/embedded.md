---
title: Embedded SDK
description: CLASP frames on microcontrollers, with no_std Rust
order: 4
---

# Embedded SDK

The `clasp-embedded` crate encodes and decodes CLASP frames on `no_std` targets, with no heap. It has two parts: `Client`, which prepares frames to send and keeps a small cache of received values, and `MiniRouter` (feature `server`), a hub for up to 4 clients.

**You supply the connection.** The crate does not open sockets, speak WebSocket, or wait for anything. You send the bytes it prepares and give it each frame you receive.

For Arduino sketches in C++, see the [Arduino SDK](arduino.md) instead.

## Installation

```toml
[dependencies]
clasp-embedded = "5.0"
# With MiniRouter:
# clasp-embedded = { version = "5.0", features = ["server"] }
```

It depends on nothing but `core`, so it should build for any target Rust supports, such as ESP32, RP2040 and STM32. It is tested on a desktop against the full codec; it has not been tested on boards.

## Connecting

| Server | How a frame travels |
|---|---|
| `clasp-relay`, `clasp-router` (WebSocket, port 7330) | One binary WebSocket message per frame, with the subprotocol `clasp`. You need a `no_std` WebSocket client |
| `clasp-router --transport tcp`, built with its `tcp` feature | Raw TCP, each frame preceded by its length as a big-endian `u32`. See [Arduino: running a router](arduino.md#running-a-router) |

`clasp-relay` has no TCP listener.

## Client

This is the whole API of `Client` in use:

```rust
use clasp_embedded::{Client, Message, Value};

/// Called with each frame the router sends.
fn on_frame(client: &mut Client, frame: &[u8]) {
    match client.process(frame) {
        Some(Message::Set { address, value }) => {
            if let Some(level) = value.as_float() {
                // a number: also in the cache now
                let _ = (address, level);
            } else if let Some(text) = value.as_str() {
                // a string, borrowed from `frame`: not cached
                let _ = text;
            }
        }
        Some(Message::Snapshot { params }) => {
            // Current values, after WELCOME and after each SUBSCRIBE
            for param in params {
                let _ = (param.address, param.value);
            }
        }
        Some(_) => {}
        None => {} // cut short, or not readable here
    }
}

fn run(mut send: impl FnMut(&[u8]), mut receive: impl FnMut(&mut [u8]) -> usize) {
    let mut client = Client::new();
    let mut rx = [0u8; 1024];

    send(client.prepare_hello("Sensor"));
    while !client.is_connected() {
        let n = receive(&mut rx);
        on_frame(&mut client, &rx[..n]);
    }

    send(client.prepare_subscribe("/lights/**"));
    send(client.prepare_set("/sensor/temp", Value::Float(25.5)));
    send(client.prepare_set("/sensor/status", "online"));

    let n = receive(&mut rx);
    on_frame(&mut client, &rx[..n]);
    let _brightness = client.get_cached("/lights/brightness");
}
```

Each `prepare_` method returns an empty slice if the frame would not fit in `TX_BUF_SIZE` (256 bytes). Answer `Message::Ping` with `encode_pong_frame`, or the router closes the connection once it has been idle.

## Limits

| | |
|---|---|
| Values cached | null, bool, integer, float. A string or bytes is passed to you but not cached; an array or map arrives as `ValueRef::Nested`, without its contents |
| Cache | 32 params, addresses up to 64 bytes. What does not fit is still returned by `process`, but not cached |
| Sending | `set`, `subscribe`, `hello`, `ping` and `pong` only: no events, streams, unsubscribe or token. A router that requires a token refuses this client |
| Receiving | An event or stream arrives as `Message::Publish` with its address only |
| Patterns in MiniRouter | `*` and `**` as whole segments; 8 subscriptions per client, up to 64 bytes each |

## MiniRouter

With the `server` feature, a hub for up to 4 clients. It answers HELLO and PING, keeps subscriptions and the last value of each param, and says who should get a SET. You do the sending:

```rust
use clasp_embedded::server::{MiniRouter, MAX_CLIENTS};
use clasp_embedded::{decode_message, frame_payload, Message};

/// `client` is your index for the connection, 0 to MAX_CLIENTS - 1.
fn on_frame(router: &mut MiniRouter, client: u8, frame: &[u8], send: &mut impl FnMut(u8, &[u8])) {
    if let Some(reply) = router.process(client, frame) {
        send(client, reply);
    }
    // Pass a SET on, unchanged, to the clients subscribed to it.
    if let Some(Message::Set { address, .. }) = frame_payload(frame).and_then(decode_message) {
        let targets = router.get_broadcast_targets(address, client);
        for id in 0..MAX_CLIENTS {
            if targets.clients[id] {
                send(id as u8, frame);
            }
        }
    }
}
```

It is not a full router: a new subscriber gets no snapshot, there is no GET, no events or streams, no tokens, and no forwarding to another router. Call `disconnect(client)` when a connection closes.

## Memory

`size_of` on a 32-bit target:

| Type | Bytes |
|-----------|------|
| `Client` | 3088 |
| of which the cache (`StateCache`) | 2824 |
| `server::MiniRouter` | 5536 |

Add your own receive buffer. A snapshot packs many params into one frame, so make it as large as you can, or subscribe to narrow patterns; a frame that was cut short is refused whole.

## Frame Format

All CLASP frames share a compact binary header:

```
Byte 0:    Magic (0x53 = 'S')
Byte 1:    Flags (clasp-embedded always writes 0x01: Fire QoS, no timestamp, binary encoding version 1)
Bytes 2-3: Payload length (big-endian u16)
Bytes 4+:  Payload (starts with the message type code)
```

| Field | Size | Value |
|---|---|---|
| Magic | 1 byte | `0x53` |
| Flags | 1 byte | Bits 7-6 QoS, bit 5 timestamp present, bit 4 encrypted, bit 3 compressed, bits 2-0 encoding version. `clasp-embedded` writes `0x01` |
| Payload length | 2 bytes | Big-endian u16 |

Header size is 4 bytes. The wire format allows payloads up to 65535 bytes. `Client` sends frames up to `TX_BUF_SIZE` (256 bytes), and reads any frame your receive buffer holds. A frame with the timestamp flag has 8 more bytes before the payload, which are skipped; encrypted and compressed frames are refused. This is the same frame as the full protocol; see [Wire Protocol](../reference/protocol-spec.md).

### Message Type Codes

The message type is the first byte of the payload. These are the codes `clasp-embedded` defines. It decodes all of them except GET and ACK, which arrive as `Message::Unknown`; from ANNOUNCE, PUBLISH, BUNDLE and RESULT it reads only the address or the count:

| Code | Name | Description |
|---|---|---|
| `0x01` | HELLO | Connection handshake |
| `0x02` | WELCOME | Handshake response |
| `0x03` | ANNOUNCE | Signal namespace advertisement |
| `0x10` | SUBSCRIBE | Subscribe to a pattern |
| `0x11` | UNSUBSCRIBE | Remove a subscription |
| `0x20` | PUBLISH | Event, stream, gesture or timeline data |
| `0x21` | SET | Set state at an address |
| `0x22` | GET | Request state at an address |
| `0x23` | SNAPSHOT | Current state of matching params (also the reply to GET) |
| `0x30` | BUNDLE | Group of messages |
| `0x40` | SYNC | Clock synchronization |
| `0x41` | PING | Keepalive request |
| `0x42` | PONG | Keepalive response |
| `0x50` | ACK | Acknowledgment |
| `0x51` | ERROR | Error response |
| `0x60` | QUERY | Signal introspection query |
| `0x61` | RESULT | Query response |

## Value Types

Values are tagged with a single-byte type code:

| Code | Type | Size | Received as `ValueRef` |
|---|---|---|---|
| `0x00` | Null | 0 bytes | `Null` |
| `0x01` | Bool | 1 byte | `Bool(bool)` |
| `0x02`, `0x03`, `0x04`, `0x05` | I8, I16, I32, I64 | 1, 2, 4, 8 bytes | `Int(i64)` |
| `0x06`, `0x07` | F32, F64 | 4, 8 bytes | `Float(f64)` |
| `0x08` | String | variable | `Str(&str)` |
| `0x09` | Bytes | variable | `Bytes(&[u8])` |
| `0x0A`, `0x0B` | Array, Map | variable | `Nested`, without the contents |

Numbers are big-endian. The crate sends integers as I64 and floats as F64. Strings and bytes are length-prefixed.

## Next Steps

- [Arduino SDK](arduino.md): the C++ library for Arduino boards
- [Rust SDK](rust.md): full-featured async client for `std` environments
- [Core Concepts](../concepts/architecture.md): understand signals, state, and the router model
- [Wire Protocol](../reference/protocol-spec.md): the full protocol
