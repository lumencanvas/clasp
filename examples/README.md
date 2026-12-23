# CLASP Examples

Examples of CLASP in JavaScript, Python, and Rust, one feature or scenario each.

## Quick Start

```bash
# Start a CLASP router first (or clasp-relay: see Running a CLASP Server)
cargo run -p clasp-router-server -- --listen 0.0.0.0:7330

# Then run any example
```

## JavaScript Examples

Located in `examples/js/`. Run with Node.js 22 or later.

```bash
cd examples/js
npm install @clasp-to/core @clasp-to/crypto @clasp-to/sdk @clasp-to/relay
```

| Example | Description |
|---------|-------------|
| `simple-publisher.js` | Basic publishing: set params, emit events, stream data |
| `simple-subscriber.js` | Subscribing with wildcards, rate limiting, epsilon filtering |
| `signal-types.js` | All 5 signal types: Param, Event, Stream, Gesture, Timeline |
| `bundles-and-scheduling.js` | Atomic bundles, scheduled execution, params and events together |
| `gestures.js` | Touch/pen input, multi-touch, pressure sensitivity, coalescing |
| `discovery.js` | Finding routers through a rendezvous server with `@clasp-to/sdk`, tags, watching |
| `locks.js` | Exclusive control, lock contention, writing only at a known revision |
| `late-joiner.js` | State synchronization for late-joining clients |
| `encrypted-signals.js` | End-to-end encryption with `@clasp-to/crypto` |
| `security-tokens.js` | CPSK tokens, scoped permissions, authentication |
| `embedded-server.js` | Integrating CLASP into your Node.js app |
| `relay-server.js` | Programmatic relay server with `@clasp-to/relay` |
| `relay-test-harness.js` | Integration test harness with ephemeral relays |
| `easy-client.js` | `@clasp-to/sdk` connect, pub/sub, rule JSON, bridge commands |
| `easy-client-devices.js` | Accounts, guests and tokens on a relay with auth |
| `easy-client-rooms.js` | Encrypted rooms, key rotation, TOFU with SDK |
| `video-relay.html` | Video streaming via CLASP relay (WebCodecs H.264) |
| `video-p2p.html` | Video calling via WebRTC with CLASP signaling |

### Run an Example

```bash
node signal-types.js
node bundles-and-scheduling.js
# etc.
```

### Video Examples (Browser)

Serve them over localhost (camera requires secure context):

```bash
# From the repository root: the pages load the client built there
(cd bindings/js && npm install && npm run build --workspace=packages/clasp-core)
python3 -m http.server 8000

# Then open:
# http://localhost:8000/examples/js/video-relay.html
# http://localhost:8000/examples/js/video-p2p.html
```

**video-relay.html**: Demonstrates CLASP relay mode video streaming:
camera capture, WebCodecs H.264 encoding, frame chunking, CLASP stream
transport, chunk reassembly, WebCodecs decoding, and canvas rendering.
Requires a browser with WebCodecs support (Chrome 94+).

**video-p2p.html**: Demonstrates P2P video calling using WebRTC with
CLASP for signaling (offer/answer/ICE exchange). Room-based presence
via CLASP params. Works in any modern browser with WebRTC support.

## Python Examples

Located in `examples/python/`. Requires Python 3.8+.

```bash
pip install clasp-to
```

| Example | Description |
|---------|-------------|
| `signal_types.py` | All 5 signal types, one client sending and one listening |
| `bundles_and_scheduling.py` | Atomic and scheduled bundles |
| `late_joiner.py` | State sync demonstration |
| `security_tokens.py` | Token-based authentication |
| `embedded_server.py` | A Python app that publishes data and takes commands |

### Run an Example

```bash
python signal_types.py
python bundles_and_scheduling.py
# etc.
```

## Rust Examples

Located in `examples/rust/`, as the examples of the `clasp-examples` workspace crate, so CI keeps them compiling. In your own project:

```toml
[dependencies]
clasp-client = "5.0"
clasp-core = "5.0"
clasp-router = "5.0"  # If embedding a router
```

| Example | Description |
|---------|-------------|
| `basic-client.rs` | Set, subscribe with a wildcard, emit, stream, get and an atomic bundle |
| `signal_types.rs` | All 5 signal types, one client sending and one listening |
| `bundles_and_scheduling.rs` | Atomic and scheduled bundles |
| `late_joiner.rs` | State synchronization |
| `security_tokens.rs` | Token authentication and refused writes |
| `encrypted-client.rs` | An end-to-end encryption session from `clasp-crypto` |
| `p2p_webrtc.rs` | Two peers over a WebRTC DataChannel, signaled through the router |
| `embedded-server.rs` | Embedding a router in your app |

### Run an Example

```bash
cargo run -p clasp-examples --example basic-client
cargo run -p clasp-examples --example signal_types
cargo run -p clasp-examples --features p2p --example p2p_webrtc
# etc.
```

## Feature Coverage

| Feature | JS | Python | Rust |
|---------|:--:|:------:|:----:|
| Params (stateful values) | signal-types | signal_types | signal_types |
| Events (one-shot triggers) | signal-types | signal_types | signal_types |
| Streams (high-frequency) | signal-types | signal_types | signal_types |
| Gestures (phased input) | gestures | signal_types | signal_types |
| Timelines (automation) | signal-types | signal_types | signal_types |
| Atomic Bundles | bundles-and-scheduling | bundles_and_scheduling | bundles_and_scheduling |
| Scheduled Bundles | bundles-and-scheduling | bundles_and_scheduling | bundles_and_scheduling |
| Wildcard Subscriptions | simple-subscriber | signal_types | basic-client |
| Late Joiner Sync | late-joiner | late_joiner | late_joiner |
| Locks | locks | - | - |
| Discovery (rendezvous) | discovery | - | - |
| Security Tokens | security-tokens | security_tokens | security_tokens |
| P2P WebRTC | video-p2p.html | - | p2p_webrtc |
| E2E Encryption | encrypted-signals, easy-client-rooms | - | encrypted-client |
| Embedded Server | embedded-server | embedded_server | embedded-server |
| Relay Server SDK | relay-server | - | - |
| Easy Client SDK | easy-client | - | - |
| SDK Accounts | easy-client-devices | - | - |
| SDK Encrypted Rooms | easy-client-rooms | - | - |
| Video Relay (WebCodecs) | video-relay.html | - | - |
| Video P2P (WebRTC) | video-p2p.html | - | - |

## Browser Demos

`examples/html/` holds single-file browser demos (`ephemeral-social.html`, `clubhouse-clone.html`, `fps-game.html`, `ghostcam.html`). Each connects to the public relay at `wss://relay.clasp.to`, set in a constant near the top of its script.

## Docker Compose

A complete development environment is available:

```bash
# From examples/: start the CLASP relay and an MQTT broker
docker compose up -d

# Stop
docker compose down
```

## Environment Variables

The examples that connect to a router read `CLASP_URL` (default `ws://localhost:7330`); `relay-server.js`, `relay-test-harness.js` and the Rust `embedded-server` and `encrypted-client` start their own. The security examples take their tokens from `READ_TOKEN`, `LIGHTS_TOKEN` and `ADMIN_TOKEN`; the discovery example its rendezvous server from `RENDEZVOUS_URL` (default `http://localhost:7340`) and `RENDEZVOUS_TOKEN`; `easy-client-devices.js` the auth server from `CLASP_AUTH_URL`; and `encrypted-signals.js` and `easy-client-rooms.js` a room password from `ROOM_PASSWORD`.

## Running a CLASP Server

Options:

1. **Desktop App**: Download from [releases](https://github.com/lumencanvas/clasp/releases)

2. **Docker**:
   ```bash
   docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay
   ```

3. **From Source**:
   ```bash
   cargo run -p clasp-router-server -- --listen 0.0.0.0:7330
   ```

## More Resources

- [Getting Started](../docs/getting-started/README.md): first connection and the examples in each language
- [SDKs](../docs/sdk/): JavaScript, Python, Rust and more
- [Reference](../docs/reference/README.md): API, protocol and CLI reference
- [Protocols](../docs/protocols/README.md): OSC, MIDI, MQTT, DMX, Art-Net and other bridges
