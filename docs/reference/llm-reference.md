---
title: LLM Reference
description: The whole CLASP API on one page, for LLM-assisted development
order: 11
---

# CLASP LLM Reference

The whole CLASP API on one page, for a coding assistant or anyone who wants it dense. Checked against 5.0. Where this page and a guide disagree, trust the [protocol specification](protocol-spec.md) and the [relay options](relay-cli.md).

## System Overview

CLASP (Creative Low-Latency Application Streaming Protocol) shares live state and events between clients through a central **router**. `clasp-relay` is the router to run. Clients connect over WebSocket; the router stores params, matches subscriptions, checks tokens, and can run rules, keep a journal, and join other relays.

- **Versions**: Rust crates and relay 5.1.0, `@clasp-to/core` 4.4.0, `@clasp-to/sdk` and `@clasp-to/crypto` 5.0.0, Python `clasp-to` 4.3.0. Wire protocol version 1
- **Ports**: 7330 WebSocket (default on; `wss://` with `--ws-tls`). Off until a flag names a port: auth HTTP (`--auth-port`, 7350 by convention), admin API (`--admin-port`), QUIC, MQTT (over TLS with `--mqtt-tls`), OSC, health, metrics, rendezvous (7340 by convention). UDP 7331 is LAN discovery
- **Units**: time is microseconds since the Unix epoch on the router's clock. TTL is seconds
- **Runtimes**: JavaScript in browsers and Node.js 22+ (older Node needs `globalThis.WebSocket` from the `ws` package), Python 3.8+, Rust 1.89+

## Common mistakes

- Python methods that send are coroutines: `await client.set(...)`. Without `await` nothing is sent.
- JavaScript `set`, `emit`, `stream`, `gesture`, `timeline` and `bundle` return nothing and need no `await`. `get` returns a promise.
- Callbacks get `(value, address)`, in that order, in every language.
- `get` on an address with no value rejects. Use `getOptional` in JavaScript to get `undefined`.
- `/a/**` matches `/a/b` and `/a/b/c`, not `/a`.
- A SET is also delivered to the sender's own matching subscriptions. Events, streams, gestures and timelines are not sent back to their sender.
- Gesture ids are integers and the phases are `start`, `move`, `end`, `cancel`.
- `write` scope does not include reading. Give both `read:` and `write:`.
- Refused writes are not exceptions. Read them from `getLastError()` (JS; also logged, but `onError` is not called), `on_error` (Python), `last_error()` (Rust).
- Use `clasp-relay`, not `clasp server`, which is a debug listener.
- Bridges only use addresses under their own prefix. To let one protocol control another, add a rule that copies the value.
- `clasp.set` is never encrypted. Only a `CryptoClient` encrypts, under a session's base path.

## Run a relay

```bash
docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay        # image has every feature
cd deploy/relay && cargo run --release -- --host 127.0.0.1      # from source, WebSocket and rendezvous only
cd deploy/relay && cargo build --release --features full        # from source, everything
```

The relay ignores a flag that needs a feature it was built without, with a warning. Features: `quic`, `mqtt-server`, `osc-server`, `journal`, `caps`, `registry`, `rules`, `federation`, `metrics`, `lens`, `defra`, `nats`, `defra-state`, `presence-redis`, or `full`.

## Install

```bash
npm install @clasp-to/core        # also @clasp-to/crypto, @clasp-to/sdk
pip install clasp-to              # import clasp
cargo add clasp-client clasp-core
cargo install clasp-cli           # the clasp command
```

## Quick Start

### JavaScript

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .connect();

client.set('/lights/brightness', 0.8);
client.subscribe('/lights/**', (value, address) => {
  console.log(address, value);
});
```

### Rust

```rust
use clasp_client::Clasp;

let client = Clasp::connect_to("ws://localhost:7330").await?;
client.set("/lights/brightness", 0.8).await?; // anything that converts into clasp_core::Value
client.subscribe("/lights/**", |value, address| {
    println!("{}: {:?}", address, value);
}).await?;
```

### Python

```python
from clasp import Clasp

client = Clasp('ws://localhost:7330', name='My App')
await client.connect()
await client.set('/lights/brightness', 0.8)

@client.on('/lights/**')
def on_light(value, address):
    print(address, value)
```

## Signal Types

| Type | Method | Storage | QoS | Late-Joiner | Use Case |
|------|--------|---------|-----|-------------|----------|
| Param | `set`/`get`/`cached` | Yes | Confirm (1) | Yes (snapshot) | Fader position, config |
| Event | `emit` | No | Confirm (1) | No | Button press, cue trigger |
| Stream | `stream` | No | Fire (0) | No | Motion capture, audio level |
| Gesture | `gesture` | No | Fire (0) | No | Touch, pen, multi-touch |
| Timeline | `timeline` | No | Commit (2) | No | Lighting cue, animation |

QoS is a label on the frame. The router delivers in order while a client is connected, and does not retry or remove duplicates. JavaScript sends timelines as Confirm. For events that must not be missed use a [resumable subscription](#resumable-subscriptions).

### Param

```javascript
// JS
client.set('/lights/brightness', 0.8);
const val = await client.get('/lights/brightness');
const cached = client.cached('/lights/brightness');
```

```rust
// Rust
client.set("/lights/brightness", 0.8).await?;
let val = client.get("/lights/brightness").await?;
let cached = client.cached("/lights/brightness");
```

The last write wins. To be stricter, a SET can carry a revision or a lock:

```javascript
client.set('/desk/fader', 0.5, { lock: true });     // only this client may write until it unlocks or disconnects (others get 401)
client.set('/desk/fader', 0.6, { unlock: true });
client.set('/desk/scene', 'b', { revision: 7 });    // refused with 400 unless the param is at revision 7
```

Rust: `set_locked`, `set_unlocked`. Other strategies (Max, Min, Merge) exist in `clasp_core::ConflictStrategy` for routers you embed.

### Event

```javascript
client.emit('/alerts/motion', { zone: 'lobby', confidence: 0.95 });
```

```rust
client.emit("/alerts/motion", serde_json::json!({"zone": "lobby"})).await?;
```

### Stream

```javascript
setInterval(() => client.stream('/audio/level', readLevel()), 16); // ~60Hz
```

```rust
client.stream("/audio/level", level).await?;
```

### Gesture

Phases: `start`, `move`, `end`, `cancel`. The id is an unsigned 32-bit integer that tells simultaneous touches apart.

```javascript
client.gesture('/input/fader', 1, 'start', { value: 0.0 });
client.gesture('/input/fader', 1, 'move', { value: 0.5 });
client.gesture('/input/fader', 1, 'end');
```

```python
await client.gesture('/input/fader', 1, 'start', {'value': 0.0})
```

```rust
use clasp_core::GesturePhase;
client.gesture("/input/fader", 1, GesturePhase::Start, serde_json::json!({"value": 0.0})).await?;
```

The router coalesces gesture moves: each flush (every 16 ms by default) sends the latest move of each moving gesture, so 240 Hz input reaches subscribers at about 60 Hz. Start and end always go through.

### Timeline

```javascript
import { timelineFrom } from '@clasp-to/core';

// Keyframe times are microseconds from the start.
client.timeline('/lights/brightness', [
  { time: 0, value: 0.0 },
  { time: 1_000_000, value: 1.0, easing: 'ease-in' },
  { time: 4_000_000, value: 0.0, easing: 'ease-out' }
], { loop: false });

// Subscribers get a map and play it; the router does not.
client.on('/lights/brightness', (value) => {
  const timeline = timelineFrom(value); // { keyframes, loop, startTime?, duration? } or null
});
```

Easing types: `linear` (default), `ease-in`, `ease-out`, `ease-in-out`, `step`, `cubic-bezier` (with `bezier: [x1, y1, x2, y2]`). On the wire the PUBLISH value is `{keyframes: [{time, value, easing, bezier?}], loop, start_time?, duration?}`.

## Address System

### Path Format

- Forward-slash separated: `/lights/brightness`, `/sensors/room/1/temp`
- Start with `/` (a router still takes `a/b` as `/a/b` for 4.x apps; deprecated)
- Case-sensitive
- Avoid a trailing slash
- At most 1024 bytes, 64 segments and, in a pattern, 8 `**`

### Wildcards

| Pattern | Matches |
|---------|---------|
| `/sensors/temperature` | Exact match only |
| `/sensors/*` | Any single level: `/sensors/humidity`, `/sensors/temp` |
| `/sensors/**` | One or more levels: `/sensors/temp`, `/sensors/room/1/temp`. Not `/sensors` |
| `/sensors/**/temp` | `**` in the middle matches zero or more levels |

### Namespace Conventions

| Prefix | Protocol |
|--------|----------|
| `/osc/` | OSC bridge |
| `/midi/` | MIDI bridge |
| `/mqtt/` | MQTT bridge |
| `/artnet/` | Art-Net bridge |
| `/dmx/` | DMX bridge |
| `/sacn/` | sACN bridge |
| `{base}/_e2e/` | Key exchange of an encrypted session on `{base}` |

### Auth Scope Format

`action:pattern` where action is `read`, `write`, `admin` or `federation`. A write scope can name the signal types it may write: `write[types]:pattern`, types separated by `|`.

```
read:/**                        # subscribe and get all paths
write:/lights/**                # write anything under /lights/ (does not include reading)
read:/sensors/*                 # read one level under /sensors/
write[param]:/mixer/**          # SET only
write[event|stream]:/input/**   # PUBLISH events and streams only
admin:/**                       # everything: write, GET and subscribe
```

`admin` covers `write` and `read`, including SUBSCRIBE. `federation` only lets a router act as a federation peer for namespaces inside its pattern; with auth on, the HELLO feature `federation` without it gives nothing. `write` allows SET and PUBLISH on its paths but not SUBSCRIBE or GET; add a `read` scope to read.

## Connection Patterns

### JavaScript

```javascript
import { ClaspBuilder, Clasp } from '@clasp-to/core';

// Builder (recommended)
const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .withToken('cpsk_...')
  .withReconnect(true, 5000)   // enabled, interval in ms
  .withFeatures(['lighting', 'audio'])
  .connect();

// Static builder
const client2 = await Clasp.builder('ws://localhost:7330')
  .withName('My App')
  .connect();
```

Builder methods: `withName(s)`, `withToken(s)`, `withReconnect(bool, intervalMs?)`, `withFeatures(string[])`, `connect()`.

Aliases: `name()`, `token()`, `reconnect()`, `reconnectInterval()`, `features()`.

### Python

```python
from clasp import Clasp

# Builder
client = await Clasp.builder('ws://localhost:7330') \
    .with_name('My App') \
    .with_token('cpsk_...') \
    .with_reconnect(True) \
    .with_features(['lighting']) \
    .connect()

# Direct constructor
client = Clasp('ws://localhost:7330',
    name='My App',
    token='cpsk_...',
    reconnect=True,
    reconnect_interval=5.0)  # seconds
await client.connect()
```

### Rust

```rust
use clasp_client::{Clasp, ClaspBuilder};

// Builder
let client = ClaspBuilder::new("ws://localhost:7330")
    .name("My App")
    .token("cpsk_...")
    .reconnect(true)
    .reconnect_interval(3000)
    .features(vec!["lighting".into()])
    .connect()
    .await?;

// Quick connect
let client = Clasp::connect_to("ws://localhost:7330").await?;
```

### Lifecycle

```javascript
client.onConnect(() => {});              // connected, also after a reconnect
client.onDisconnect((reason) => {});
client.onReconnect((attempt) => {});     // an attempt starts; it may fail
client.onError((error) => {});           // connection errors, not refused writes
client.getLastError();                   // last refusal: { code, message, address? } or null
client.connected; client.session; client.server; client.time();
client.close();                          // stops reconnecting too
```

Python: `on_connect`, `on_disconnect`, `on_error`, `connected`, `session_id`, `server`, `time()`, `await close()`, and `run()` for a plain (not async) program. Rust: `is_connected()`, `session_id()`, `last_error()`, `time()`, `close().await`.

## State Operations

| Operation | JS | Python | Rust |
|-----------|----|----|------|
| Set | `client.set(addr, val)` | `await client.set(addr, val)` | `client.set(addr, val).await?` |
| Set w/ TTL | `client.set(addr, val, { ttl: 60 })` | `await client.set(addr, val, ttl=60)` | `client.set_with_ttl(addr, val, Ttl::Sliding(60)).await?` |
| Get | `await client.get(addr)` | `await client.get(addr)` | `client.get(addr).await?` |
| Get or nothing | `await client.getOptional(addr)` | | |
| Delete | `client.set(addr, null)` writes null, which subscribers get | `None` | `Value::Null` |
| Cached | `client.cached(addr)` | `client.cached(addr)` | `client.cached(addr)` |

Python `get` accepts `timeout=5.0`. Rust `cached` returns `Option<Value>`.

### Per-Message TTL

Values can be given a time-to-live (TTL) in seconds. Expired values are removed from router state by a periodic sweep, so they can outlive the TTL by up to a minute. Subscribers are not told.

| Mode | JS | Python | Rust | Behavior |
|------|-----|--------|------|----------|
| Sliding | `{ ttl: 60 }` | `ttl=60` | `Ttl::Sliding(60)` | Resets on each write |
| Absolute | `{ ttl: 60, absolute: true }` | `ttl=60, absolute=True` | `Ttl::Absolute(60)` | Counts from the last write; reads do not extend it |
| Never | `{ ttl: 0 }` | `ttl=0` | `Ttl::Never` | No expiry |
| Relay default | omit `ttl` | omit `ttl` | `set` | The TTL an earlier SET gave the param, else the relay's `--param-ttl` (1 hour unless changed) |

Wire format: SET message flags byte, bit 4 (`has_ttl`). When set, a big-endian u32 follows the value (and the revision, if present): seconds in the low 31 bits, and bit 31 set for absolute mode. On a router a GET or snapshot does not count as an access, so both modes expire a param the same time after its last write.

## Subscriptions

### JavaScript

```javascript
// Returns unsubscribe function
const unsub = client.subscribe('/sensors/**', (value, address) => {
  console.log(address, value);
}, { maxRate: 30, epsilon: 0.01 });

// Events
const unsub2 = client.on('/alerts/**', (payload, address) => {
  console.log('Alert:', address, payload);
});

unsub(); // unsubscribe
```

### Python

```python
@client.on('/sensors/**', max_rate=30, epsilon=0.01)
async def on_sensor(value, address):  # plain def works too
    print(address, value)

# Or functional
unsub = client.subscribe('/sensors/**', callback)
unsub()
```

### Rust

```rust
let id = client.subscribe("/sensors/**", |value, address| {
    println!("{}: {:?}", address, value);
}).await?; // returns an id
client.unsubscribe(id).await?;
```

### SubscribeOptions

| Option | Type | Description |
|--------|------|-------------|
| `maxRate` (`max_rate` in Python) | number | Most updates per second for each address. The router applies it and always sends the last value |
| `epsilon` | number | Smallest numeric change worth sending. Applied by the router |

### Resumable subscriptions

For events a client must not miss. The relay keeps events whose address matches `--replay-pattern`; the client remembers its place and gets what it missed after a reconnect.

```bash
clasp-relay --replay-pattern "/cues/**"
```

```javascript
const sub = client.subscribeResumable('/cues/**', callback, { after: savedCursor });
sub.cursor();        // save this to resume after a page reload
sub.unsubscribe();
```

Python: `client.subscribe_resumable(pattern, callback, after=None)`. Error 410 means the log no longer holds everything after that cursor.

## Bundles

A group the router applies together. If the session may not write one of the entries, the whole bundle is refused with 403. `at` schedules it on the router's clock, up to one hour ahead, with at most 256 waiting per session.

### JavaScript

```javascript
// Atomic
client.bundle([
  { set: ['/lights/r', 255] },
  { set: ['/lights/g', 0] },
  { emit: ['/cues/go', { scene: 'finale' }] }
]);

// Scheduled (5 seconds from now)
client.bundle([
  { set: ['/lights/brightness', 1.0] }
], { at: client.time() + 5_000_000 });
```

### Python

```python
await client.bundle([
    {'set': ['/lights/r', 255]},
    {'emit': ['/cues/go', {'scene': 'finale'}]},
], at=client.time() + 5_000_000)
```

### Rust

```rust
use clasp_core::{Message, SetMessage};

let set = |address: &str, value: i64| Message::Set(SetMessage {
    address: address.into(),
    value: value.into(),
    revision: None,
    lock: false,
    unlock: false,
    ttl: None,
});
client.bundle(vec![set("/lights/r", 255), set("/lights/g", 0)]).await?;
client.bundle_at(vec![set("/lights/b", 0)], client.time() + 5_000_000).await?;
```

## Protocol Bridges

| Bridge | External Address | CLASP Address | Signal Mapping | CLI |
|--------|-----------------|---------------|----------------|-----|
| OSC | `/synth/volume` | `/osc/synth/volume` | message -> Param | `clasp bridge -b osc -a 0.0.0.0:9000` |
| MIDI | Ch 0, CC 74 | `/midi/default/ch/0/cc/74` | CC, bend -> Param; note, program -> Event | `clasp bridge -b midi` |
| MQTT | `sensors/temp` | `/mqtt/sensors/temp` | message -> Param | `clasp bridge -b mqtt -a localhost:1883` |
| Art-Net | Universe 1, Ch 1 | `/artnet/1/1` | changed channel -> Param (0-255) | `clasp bridge -b artnet` |
| DMX (USB, output) | Universe 0, Ch 100 | `/dmx/0/100` | Param -> channel | `clasp bridge -b dmx -a PORT -o interface=enttec-pro` |
| sACN | Universe 2, Ch 50 | `/sacn/2/50` | channel -> Param (0-255) | `clasp bridge -b sacn -o 'universes=[2]'` |
| HTTP | `PUT /api/lights/on` | `/http/lights/on` | GET -> cached value, PUT -> Set, POST -> Event | `clasp bridge -b http` (127.0.0.1:3000; another address needs `-o token=SECRET`) |
| WebSocket | `{"address","value"}` | the given address | JSON -> Param | `clasp bridge -b websocket -a 0.0.0.0:8080` |
| Socket.IO | event name | `/socketio/{event}` | event -> Param (SET) | `clasp bridge -b socketio -a URL` |

The default namespaces are `/osc`, `/midi`, `/mqtt`, `/artnet`, `/dmx`, `/sacn`, `/http`, `/ws` and `/socketio`; change one with `-o namespace=/stage/osc`. SETs the router delivers under a bridge's namespace go out through its protocol (DMX only sends). The relay's embedded MQTT and OSC servers are separate and take `--mqtt-namespace` and `--osc-namespace` (defaults `/mqtt` and `/osc`).

## Auth System

### Token Types

| Type | Prefix | Signing | Use Case |
|------|--------|---------|----------|
| CPSK | `cpsk_` | None: a random string the relay remembers until it restarts | Register, login, guest |
| Capability | `cap_` | Ed25519 | Delegatable, offline-verifiable |
| Entity | `ent_` | Ed25519 | Device/service identity |
| Signed | `rtk_` | Ed25519 | Issued by the auth endpoints instead of CPSK with `--token-signing-key`; every pod with the key accepts them |

### CPSK Flow

The relay needs an app config, whose scopes every user and guest gets. Scopes in a request are ignored.

```json
{ "scopes": ["read:/app/**", "write:/app/{userId}/**"] }
```

```bash
clasp-relay --auth-port 7350 --auth-db ./auth.db --app-config ./app.json --admin-token ./admin.token

# Register
curl -X POST http://localhost:7350/auth/register -H 'content-type: application/json' \
  -d '{"username":"alice","password":"a-long-password"}'
# Returns: { "token": "cpsk_...", "user_id": "...", ... }

# Login
curl -X POST http://localhost:7350/auth/login -H 'content-type: application/json' \
  -d '{"username":"alice","password":"a-long-password"}'

# Guest
curl -X POST http://localhost:7350/auth/guest -H 'content-type: application/json' -d '{}'
```

`{userId}` is the issued `user_id`. Without an app config, `--auth-port` gives every guest and login `read:/**` and `write:/**`, as 4.5 did, with a warning (deprecated): give an app config, or `--no-guest --no-register`. `--admin-token FILE` creates a token with `admin:/**` in that file. Write rules, rate limits and what each user may see are in the [App Config Schema](app-config-schema.md). `clasp token create` only makes tokens for your own router built with the crates; a relay does not accept them.

Connect with token:

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('cpsk_a1b2c3...')
  .connect();
```

### Capability Tokens

Ed25519-signed, UCAN-style, delegatable. A token without an audience is a bearer token (presented, not delegated); one with `--audience <pubkey>` is a grant (delegated by that key, never presented). Relays verify every link of the chain. They cannot be revoked before they expire. `--trust-anchor` needs `--auth-port`: without auth the relay stays open to everyone.

```bash
# Generate keypairs; the relay gets the root's public key as raw bytes
clasp key generate -o signing.key
clasp key show signing.key | xxd -r -p > signing.pub   # clasp-relay --trust-anchor signing.pub

# Bearer token, acting for a subject that app config rules check
clasp token cap create -k signing.key -s "write:/lights/**" --subject desk-1 -e 30d

# Grant to another key, which delegates a narrower bearer token
clasp token cap create -k signing.key -s "write:/lights/**" --audience $CHILD_PUBKEY_HEX -e 30d
clasp token cap delegate $GRANT -k child.key -s "write:/lights/room1/**" -e 7d

# Verify
clasp token cap verify $TOKEN --trust-anchor signing.key
```

## E2E Encryption

`crypto.set`, `crypto.emit` and `crypto.subscribe` encrypt and decrypt under a session's base path. Calls on the plain `clasp` client do not. The router still sees addresses, sizes and timing.

### JavaScript

```javascript
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto';

const crypto = new CryptoClient(clasp, {
  identityId: 'device-1',
  store: new MemoryKeyStore(),
});
const session = crypto.session('/myapp/signals', {
  rotationInterval: 3600000,
});
await session.start();
await session.enableEncryption();   // the first member creates the group key
// await session.requestGroupKey(); // everyone else asks for it

crypto.subscribe('/myapp/signals/**', (value, address) => console.log(address, value));
await crypto.set('/myapp/signals/level', 0.5);
```

### Rust

```rust
use clasp_crypto::{E2ESession, E2ESessionConfig, MemoryKeyStore};

let store = Arc::new(MemoryKeyStore::new());
let mut session = E2ESession::new(E2ESessionConfig {
    identity_id: "device-1".into(),
    base_path: "/myapp/signals".into(),
    store,
    on_key_change: None,
    password_hash: None,
    rotation_interval: Some(Duration::from_secs(3600)),
    on_rotation: None,
    max_announcement_age: None,
});
session.start().await?;
session.enable_encryption().await?;
```

### Cryptography

- **Key agreement**: ECDH P-256
- **Key derivation**: HKDF-SHA256
- **Symmetric**: AES-256-GCM
- **Identity**: ECDSA P-256 key per identity, signs announcements and key exchange (wire v2)
- **Fingerprinting**: SHA-256 (TOFU pins identity keys)

### Key Exchange Protocol

1. Alice publishes a signed announcement (ECDH pubkey, identity key) to `{base}/_e2e/pubkey/alice`
2. Bob publishes his to `{base}/_e2e/pubkey/bob`
3. Alice checks Bob's signature (and password proof in gated rooms), pins his identity key, derives a shared secret via ECDH
4. Alice seals the group key for Bob, signs it, EMITs to `{base}/_e2e/keyex/bob`
5. Bob checks the signature and that it is for him, then opens the group key. A later replacement is taken only from a pinned peer and only if newer.

### Envelope Format

```json
{ "_e2e": 1, "v": 2, "from": "<sender id>", "ct": "<base64 ciphertext>", "iv": "<base64 12-byte IV>" }
```

### Key Storage Backends

| Backend | Platform | Persistence |
|---------|----------|-------------|
| `MemoryKeyStore` | Any | None (testing) |
| `IndexedDBKeyStore` | Browser | IndexedDB |
| `FileSystemKeyStore` | Rust (`fs-store` feature) | JSON files |

## Router Configuration

### RouterConfig Key Fields

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `name` | String | `"Clasp Router"` | Router display name |
| `features` | Vec<String> | `param`, `event`, `stream`, `timeline`, `gesture` | Feature tags sent in WELCOME |
| `max_sessions` | usize | `100` | Max concurrent clients (0 = unlimited) |
| `session_timeout` | u64 | `300` | Idle timeout (seconds). A session with no traffic either way this long is sent a PING (and a WebSocket ping); if nothing comes back by the next sweep it is closed with ERROR 502. `0` disables it |
| `security_mode` | SecurityMode | `Open` | `Open` or `Authenticated` |
| `max_subscriptions_per_session` | usize | `1000` | Subscriptions per session (0 = unlimited); past it SUBSCRIBE gets ERROR 429 |
| `gesture_coalescing` | bool | `true` | Coalesce rapid gesture updates |
| `gesture_coalesce_interval_ms` | u64 | `16` | Min interval between coalesced dispatches |
| `max_messages_per_second` | u32 | `1000` | Per-session rate limit in operations per second, a BUNDLE counting its messages (0 = unlimited) |
| `rate_limit_burst` | u32 | `0` | Burst above the rate (0 = twice the rate) |
| `rate_limiting_enabled` | bool | `true` | Enable rate limiting |
| `state_config` | RouterStateConfig | 1 hour param TTL | State store limits and TTLs |

### SecurityMode

```rust
pub enum SecurityMode {
    Open,           // no auth required
    Authenticated,  // a token required (CPSK, signed, capability or entity, per the validators)
}
```

### Embedded Router (Rust)

```rust
use clasp_core::SecurityMode;
use clasp_router::{Router, RouterConfigBuilder};

let config = RouterConfigBuilder::new()
    .name("My Router")
    .max_sessions(128)
    .security_mode(SecurityMode::Authenticated)
    .build();

// Authenticated mode also needs a validator: router.with_validator(...)
let router = Router::new(config);
router.serve_websocket("0.0.0.0:7330").await?;
```

## Server Features

### Rules Engine

Enable: `clasp-relay --rules ./rules.json`

```json
{
  "rules": [{
    "id": "temp-alert",
    "name": "High Temperature Alert",
    "enabled": true,
    "trigger": { "type": "on_threshold", "address": "/sensors/temp", "above": 30.0 },
    "conditions": [
      { "address": "/system/alerts-enabled", "op": "eq", "value": true }
    ],
    "actions": [
      { "type": "set", "address": "/hvac/fan", "value": true },
      { "type": "publish", "address": "/alerts/high-temp", "value": { "msg": "Temperature exceeded 30C" } }
    ],
    "cooldown": 60
  }]
}
```

**Trigger types**: `on_change` (pattern match), `on_threshold` (above/below), `on_event` (event pattern), `on_interval` (seconds).

**Condition operators**: `eq`, `ne`, `gt`, `gte`, `lt`, `lte`.

**Action types**: `set` (fixed value), `publish` (emit event), `set_from_trigger` (copy with transform), `delay` (pause ms).

**Transforms**: `identity`, `scale` (factor + offset), `clamp` (min/max), `threshold` (`true` above its `value`, else `false`; other outputs are refused), `invert` (1.0 - input).

### Persistence

```bash
clasp-relay --journal /data/state.db
```

- Snapshots + append-only journal (SQLite)
- A `REPLAY` message queries history (no client method sends one yet)
- `MemoryJournal` for testing, `SqliteJournal` for production

### Federation

Hub-leaf topology for multi-site scaling.

```bash
# Hub: a plain relay
clasp-relay

# Leaf: connects to the hub and owns its namespaces
clasp-relay --federation-hub ws://hub:7330 --federation-id site-a --federation-namespace "/site-a/**"
```

State synchronization, conflict resolution, and link management between routers.

### Discovery

- **mDNS**: `_clasp._tcp.local.` service; `clasp-router --announce`, `clasp-relay --announce` (with the `announce` feature) or Rust `ServiceAdvertiser` announces, Rust `Discovery` browses.
- **UDP Broadcast**: port 7331, Rust `BroadcastResponder` and `Discovery` only
- **Rendezvous**: HTTP registry hosted by `clasp-relay --rendezvous-port 7340`; devices register through `POST /api/v1/register`

```javascript
import { discover } from '@clasp-to/sdk';
const routers = await discover({ rendezvousUrl: 'http://relay.example.com:7340', tag: 'production' });
```

## CLI Commands

| Command | Description | Key Flags |
|---------|-------------|-----------|
| `clasp server` | Debug listener, not a router (prints traffic). Use `clasp-relay` for a router | `-p` protocol (default quic), `-P` port (default 7331), `-b` bind |
| `clasp pub <ADDR> <VAL>` | Send a SET (or an event with `--event`); VAL is JSON, else a string | `-s` server URL (default `ws://localhost:7330`, env `CLASP_ROUTER`), `--token` (env `CLASP_TOKEN`) |
| `clasp sub <PATTERN>` | Print `ADDRESS VALUE` per update until Ctrl-C | `-s` server URL, `--token` |
| `clasp osc` | Print OSC messages received (does not connect to a router) | `-p` port (default 9000) |
| `clasp mqtt` | Print MQTT messages received (does not connect to a router) | `-H` host, `-p` port, `--client-id` |
| `clasp http` | Debug HTTP server (does not connect to a router) | `-b` bind, `--base-path` |
| `clasp websocket` | Debug WebSocket endpoint (does not connect to a router) | `-m` mode (server/client) |
| `clasp bridge` | Run a protocol bridge against a router (osc, midi, artnet, sacn, dmx, mqtt, websocket, http, socketio) | `-b` protocol, `-a` addr, `-r` router, `--token`, `-o` key=value opts |
| `clasp key generate` | Ed25519 keypair | `-o` output file |
| `clasp key show <PATH>` | Show public key | `--format` hex/did |
| `clasp token create` | CPSK token for a router you embed; a relay does not accept it | `-s` scopes, `-e` expires |
| `clasp token list` | List tokens | `--show-expired` |
| `clasp token show`, `revoke`, `prune` | Inspect, remove, and clean up the local list | |
| `clasp token cap create` | Capability token | `-k` key, `-s` scopes |
| `clasp token cap delegate` | Delegate cap | `-k` key, `-s` scopes |
| `clasp token cap verify` | Verify cap | `--trust-anchor` key |
| `clasp token entity keygen` | Entity keypair | `-t` type (device/user/service/router) |
| `clasp token entity mint` | Entity token | `-k` key |
| `clasp identity`, `entity`, `journal`, `crypto` | Identities, the registry, journal queries, key tools | see `--help` |
| `clasp info` | Version info | |

Global flags: `-c` config file, `-l` log level, `--json-logs`.

## Transports

| Transport | Crate Feature | Protocol | Use Case |
|-----------|--------------|----------|----------|
| WebSocket | `websocket` (default) | TCP + HTTP upgrade | Standard, browser-compatible |
| QUIC | `quic` | UDP + TLS 1.3 | Low latency, multiplexed |
| TCP | `tcp` | Raw TCP | Simple, reliable |
| UDP | `udp` | Raw UDP | Lowest latency, no guarantees |
| Serial | `serial` | USB/UART | Microcontrollers, hardware |
| BLE | `ble` | Bluetooth LE | Mobile, IoT |
| WebRTC | `p2p` (on clasp-client) | ICE/DTLS/SCTP | Peer-to-peer, NAT traversal |

## Wire Protocol

### Frame Format

```
Offset  Size   Field
0       1      Magic byte (0x53 = 'S')
1       1      Flags: bits 7-6 QoS (00 Fire, 01 Confirm, 10 Commit),
               bit 5 timestamp present, bits 4-3 reserved (encrypted, compressed),
               bits 2-0 encoding version (0 = MessagePack legacy, 1 = binary)
2       2      Payload length (big-endian u16)
[4]     [8]    Timestamp (only if flag bit 5 is set, u64 microseconds)
4/12    N      Payload (binary-encoded message)
```

Header: 4 bytes, or 12 with a timestamp. Max payload: 65535 bytes (u16). Strings are a big-endian u16 length followed by UTF-8 bytes.

### Message Type Codes

| Code | Name | Direction | Description |
|------|------|-----------|-------------|
| `0x01` | HELLO | C -> S | Client handshake (version, name, features, token) |
| `0x02` | WELCOME | S -> C | Handshake reply (session ID, server name, features, server time) |
| `0x03` | ANNOUNCE | C -> S | The signals a client provides, for QUERY |
| `0x04` | FEDERATION_SYNC | S <-> S | Router-to-router federation sync |
| `0x10` | SUBSCRIBE | C -> S | Subscribe to a pattern (options include `resume`) |
| `0x11` | UNSUBSCRIBE | C -> S | Remove a subscription |
| `0x20` | PUBLISH | both | Event, stream, gesture or timeline data |
| `0x21` | SET | both | Set a param value; the router sends it on to subscribers |
| `0x22` | GET | C -> S | Request a param value |
| `0x23` | SNAPSHOT | S -> C | Current state for a subscription's matching params |
| `0x24` | REPLAY | C -> S | Request a journal replay |
| `0x25` | LOGGED | S -> C | Event with its log sequence, for resumable subscriptions |
| `0x30` | BUNDLE | C -> S | Group of messages applied together |
| `0x40` | SYNC | both | Clock synchronization |
| `0x41` | PING | both | Keepalive request |
| `0x42` | PONG | both | Keepalive response |
| `0x50` | ACK | S -> C | Acknowledgment of SET and BUNDLE to clients that ask for it, and the end of a resumable catch-up |
| `0x51` | ERROR | S -> C | Error with code, message, optional address |
| `0x60` | QUERY | C -> S | Signal introspection query |
| `0x61` | RESULT | S -> C | Query response |

Events, streams, gestures and timelines are all PUBLISH (0x20); the signal type is in the PUBLISH flags.

### Value Type Codes

| Code | Type | Size |
|------|------|------|
| `0x00` | Null | 0 bytes |
| `0x01` | Bool | 1 byte |
| `0x02` | I8 | 1 byte |
| `0x03` | I16 | 2 bytes (big-endian) |
| `0x04` | I32 | 4 bytes (big-endian) |
| `0x05` | I64 | 8 bytes (big-endian) |
| `0x06` | F32 | 4 bytes (big-endian) |
| `0x07` | F64 | 8 bytes (big-endian) |
| `0x08` | String | u16 length + UTF-8 |
| `0x09` | Bytes | u16 length + raw bytes |
| `0x0A` | Array | u16 count + typed values |
| `0x0B` | Map | u16 count + (string key + typed value) |

### Error Codes

| Code | Meaning |
|------|---------|
| 100, 102 | Defined (bad frame, unsupported version) but not sent: the router logs and drops a frame it cannot decode |
| 101 | A second HELLO, or a bundle scheduled over an hour ahead |
| 200, 201, 202 | Bad address, no value at the address, bad pattern |
| 300, 301, 302 | No or unknown token, missing scope, token expired |
| 400, 401 | Revision conflict (or another store refusal, such as a full store), locked by another client |
| 402 | Defined, not sent: a write an app config rule refuses gets 403 |
| 404 | A P2P signal's target session is not connected |
| 403 | A write rule refused it, or a bundle entry the session may not write |
| 410 | Replay cursor is older than the event log |
| 429 | Over the rate, subscription, bus subject, signal registry or scheduled bundle limit |
| 500 | Internal error (no token validator, a failed journal query) |
| 501 | Not available now: REPLAY without a journal, a `--strict-params` write while NATS does not answer, an unreachable P2P target's pod |
| 502 | Idle past the session timeout and no answer to a ping; the session is closed |
| 503 | This client is too slow and messages were dropped, or it is being disconnected for that; at HELLO, a token that cannot be checked right now (retry) |

After 300 or 302 during connect, clients stop reconnecting: get a new token and connect again.

### Connection Handshake

1. Client sends `HELLO` (name, features, optional token)
2. Server validates the token (if auth is enabled); on failure it sends `ERROR` and closes
3. Server sends `WELCOME` (session ID, server name, features, server time). The `resume` feature bit (0x02) means the router has an event log.
4. For each `SUBSCRIBE`, the server sends a `SNAPSHOT` of the matching params, if there are any. A plain SUBSCRIBE is not acknowledged.
5. Normal message exchange begins

See [Wire Protocol](protocol-spec.md) for the full message layouts.

## Rust Crates Map

| Crate | Layer | Purpose | Key Exports | Features |
|-------|-------|---------|-------------|----------|
| `clasp-core` | Foundation | Types, codec, addressing | `Message`, `Value`, `SignalType`, `Address`, `ParamState`, `ConflictStrategy` | None |
| `clasp-transport` | Networking | Network transports | `WebSocketTransport`, `QuicTransport`, `UdpTransport`, `SerialTransport`, `BleTransport` | `websocket`, `tcp`, `udp`, `quic` (these four by default), `websocket-tls`, `serial`, `ble`, `webrtc`, `metrics`, `full` |
| `clasp-client` | Application | Async client | `Clasp`, `ClaspBuilder` | `p2p` |
| `clasp-router` | Application | Router impl | `Router`, `RouterConfig`, `RouterState` | `websocket` (default), `websocket-tls`, `quic`, `tcp`, `mqtt-server`, `mqtts`, `osc-server`, `journal`, `rules`, `federation`, `metrics`, `nats`, `defra-state`, `full` (transports and protocol servers) |
| `clasp-bridge` | Networking | Protocol bridges | `Bridge`, `BridgeConfig`, `AddressMapping` | `osc`, `midi`, `artnet`, `dmx`, `mqtt`, `http`, `websocket` (default), `sacn`, `socketio`, `lens` |
| `clasp-discovery` | Networking | Service discovery | `DiscoveryConfig`, `DiscoveryEvent` | `mdns`, `broadcast` (default), `rendezvous` |
| `clasp-embedded` | Standalone | no_std MCU client | `Client`, `Value`, `MiniRouter` | `client` (default), `server`, `alloc` |
| `clasp-caps` | Extension | Ed25519 capability tokens | `CapabilityToken`, `CapabilityValidator` | None |
| `clasp-registry` | Extension | Entity registry | `Entity`, `EntityStore`, `EntityValidator` | `sqlite` |
| `clasp-rules` | Extension | Rules engine | `Rule`, `RulesEngine`, `Trigger`, `RuleAction` | None |
| `clasp-journal` | Extension | State persistence | `Journal`, `SqliteJournal`, `MemoryJournal` | `sqlite`, `integrity` |
| `clasp-federation` | Extension | Multi-router federation | `FederationManager`, `FederationConfig`, `FederationLink` | None |
| `clasp-crypto` | Extension | E2E encryption | `E2ESession`, `CryptoClient`, `MemoryKeyStore`, `FileSystemKeyStore` | `client`, `fs-store` |
| `clasp-wasm` | Standalone | WebAssembly bindings (not on npm) | WASM client | `p2p` |
| `clasp-identity`, `clasp-lens`, `clasp-bus`, `clasp-presence` | Extension | Identities, WASM transforms, cluster bus over NATS, cluster presence in Redis | | |
| `clasp-*-defra`, `clasp-defra-bridge`, `clasp-defra-transport` | Extension | DefraDB backends for state, journal, registry and config | | |
| `clasp-cli` | Tool | The `clasp` command | | |

Typical `Cargo.toml` for a full application:

```toml
[dependencies]
clasp-router = { version = "5.0", features = ["rules", "journal"] }
clasp-bridge = { version = "5.0", features = ["osc", "midi", "artnet"] }
clasp-journal = { version = "5.0", features = ["sqlite"] }
clasp-rules = "5.0"
clasp-caps = "5.0"
clasp-crypto = { version = "5.0", features = ["client"] }
```

## Common Patterns

### Late-Joiner Sync

Clients receive a SNAPSHOT on connect with the current param values their token may read (empty on a cluster relay unless `--welcome-snapshot full`), and each SUBSCRIBE gets one for its pattern. No extra code needed: a `subscribe` callback is called once with the current value of each matching param, then on every change. After a reconnect it is called once more with the current value of each.

```javascript
// Late joiner automatically gets current brightness
client.subscribe('/lights/brightness', (val, addr) => {
  updateUI(val); // called with the current value, then on changes
});
```

### Bridge Chaining

External protocol -> CLASP -> web UI:

```bash
# Terminal 1: a router
docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay

# Terminal 2: bridge OSC into CLASP
clasp bridge -b osc -a 0.0.0.0:9000
```

```javascript
client.subscribe('/osc/**', (value, address) => {
  console.log('OSC signal:', address, value);
});
```

To make that OSC value drive a light on an Art-Net bridge, the relay needs a rule:

```json
{
  "rules": [{
    "id": "fader-to-dimmer",
    "trigger": { "type": "on_change", "pattern": "/osc/1/fader1" },
    "actions": [{
      "type": "set_from_trigger",
      "address": "/artnet/0/1",
      "transform": { "type": "scale", "factor": 255, "offset": 0 }
    }]
  }]
}
```

### E2E Encrypted Group Room

```javascript
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto';

const crypto = new CryptoClient(clasp, {
  identityId: 'alice',
  store: new MemoryKeyStore(),
});

const room = crypto.session('/rooms/private', {
  rotationInterval: 3600000,
  passwordHash: 'sha256-of-shared-password', // never sent; peers prove it per message
});
await room.start();
await room.enableEncryption();

await crypto.emit('/rooms/private/chat', { text: 'hi' }); // encrypted
// clasp.emit(...) on the same address would send plaintext
```

### Scheduled Cue Execution

```javascript
const cueTime = client.time() + 10_000_000; // 10 seconds from now

client.bundle([
  { set: ['/lights/scene', 'dramatic'] },
  { set: ['/audio/track', 'thunder.wav'] },
  { emit: ['/cues/go', { name: 'storm' }] }
], { at: cueTime });
```

### Reconnection with State Recovery

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('Resilient App')
  .withReconnect(true, 3000)
  .connect();

client.onConnect(() => {
  console.log('Connected again: subscriptions are restored and current values follow');
});
```

```rust
use std::sync::Arc;

let client = Arc::new(ClaspBuilder::new("ws://localhost:7330")
    .name("Resilient App")
    .reconnect_interval(3000)
    .connect()
    .await?);
client.start_reconnect_loop(); // Rust reconnects only when you start this
```

On reconnect, all subscriptions are re-established and the router sends a fresh SNAPSHOT.
