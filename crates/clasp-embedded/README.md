# clasp-embedded

A `no_std` encoder, decoder and small state cache for the CLASP binary protocol, for microcontrollers. It allocates nothing.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

You supply the connection. Nothing here opens a socket, speaks WebSocket or waits: you send the bytes it prepares and hand it the bytes you receive, one whole frame at a time.

## Client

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

### The connection

- **WebSocket** (`clasp-relay`, `clasp-router`): one frame is one binary message, with the subprotocol `clasp`. Bring your own WebSocket client.
- **TCP** (`clasp-router` built with its `tcp` feature): each frame is preceded by its length as a big-endian `u32`. `clasp-relay` has no TCP listener.

## MiniRouter

With the `server` feature, a hub for up to 4 clients. It answers HELLO and PING, keeps subscriptions and the last value of each param, and says who should get a SET. You do the sending:

```rust
# #[cfg(feature = "server")]
# mod hub {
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
# }
```

It is not a full router: a new subscriber gets no snapshot, there is no GET, no events or streams, no tokens, and no forwarding to another router. Call `disconnect(client)` when a connection closes.

## Limits

| | |
|---|---|
| Values cached | null, bool, integer, float. A string or bytes is passed to you but not cached; an array or map arrives as `ValueRef::Nested`, without its contents |
| Cache | 32 params, addresses up to 64 bytes. What does not fit is still returned by `process`, but not cached |
| Sending | `set`, `subscribe`, `hello`, `ping` and `pong` only: no events, streams, unsubscribe or token. A router that requires a token refuses this client |
| Receiving | An event or stream arrives as `Message::Publish` with its address only |
| Patterns in MiniRouter | `*` and `**` as whole segments; 8 subscriptions per client, up to 64 bytes each |

## Memory

`size_of` on a 32-bit target:

| Type | Bytes |
|-----------|------|
| `Client` | 3088 |
| of which the cache (`StateCache`) | 2824 |
| `server::MiniRouter` | 5536 |

Add your own receive buffer. A snapshot packs many params into one frame, so make it as large as you can, or subscribe to narrow patterns; a frame that was cut short is refused whole.

## Features

```toml
[dependencies]
clasp-embedded = "5.0"

# With MiniRouter:
clasp-embedded = { version = "5.0", features = ["server"] }
```

| Feature | Adds |
|---|---|
| `server` | `server::MiniRouter` |
| `alloc` | `ValueExt`, an owned value with strings and bytes |
| `client` | Nothing: `Client` is always there. On by default |

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
