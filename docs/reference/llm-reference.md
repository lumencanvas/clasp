---
title: LLM Reference
description: Comprehensive CLASP reference for LLM-assisted development
order: 11
---

# CLASP LLM Reference

Dense, structured reference for LLM code generation. Covers every API surface, wire format detail, and configuration option across all SDKs. Use this page to generate correct CLASP code without consulting multiple docs.

## System Overview

CLASP (Control Linkage and Signal Protocol) is a real-time signal routing protocol. Architecture: hub-spoke with a central **router** that clients connect to via WebSocket, QUIC, or other transports. The router manages state, routes signals, enforces auth, runs a rules engine, and handles federation.

- **Version**: 5.0 (Rust crates and relay 5.0.0, `@clasp-to/core` 4.4.0, Python `clasp-to` 4.3.0)
- **Rust crates**: 16 (see Crate Map below)
- **SDKs**: JavaScript (`@clasp-to/core`), Python (`clasp-to`), Rust (`clasp-client`), Embedded (`clasp-embedded`)
- **Default port**: 7330 (WebSocket), 7331 (QUIC/server), 7350 (auth HTTP)
- **Time unit**: microseconds (server-synchronized)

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
client.set("/lights/brightness", Value::Float(0.8)).await?;
client.subscribe("/lights/**", |value, address| {
    println!("{}: {:?}", address, value);
}).await?;
```

### Python

```python
from clasp import Clasp

client = Clasp('ws://localhost:7330', name='My App')
await client.connect()
client.set('/lights/brightness', 0.8)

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
| Gesture | `gesture` | Phase only | Fire (0) | No | Touch, pen, multi-touch |
| Timeline | `timeline` | No | Commit (2) | No | Lighting cue, animation |

### Param

```javascript
// JS
client.set('/lights/brightness', 0.8);
const val = await client.get('/lights/brightness');
const cached = client.cached('/lights/brightness');
```

```rust
// Rust
client.set("/lights/brightness", Value::Float(0.8)).await?;
let val = client.get("/lights/brightness").await?;
let cached = client.cached("/lights/brightness");
```

Conflict resolution strategies: LWW (last-writer-wins, default), Max, Min, Lock, Merge.

### Event

```javascript
client.emit('/alerts/motion', { zone: 'lobby', confidence: 0.95 });
```

```rust
client.emit("/alerts/motion", Value::from_json(r#"{"zone":"lobby"}"#)?).await?;
```

### Stream

```javascript
setInterval(() => client.stream('/audio/level', readLevel()), 16); // ~60Hz
```

```rust
client.stream("/audio/level", Value::Float(level)).await?;
```

### Gesture

Phases: `begin`, `update`, `end` (JS/Rust) or `start`, `move`, `end`, `cancel` (wire level).

```javascript
client.gesture('/input/fader', 'fader-1', 'begin', { value: 0.0 });
client.gesture('/input/fader', 'fader-1', 'update', { value: 0.5 });
client.gesture('/input/fader', 'fader-1', 'end');
```

```rust
client.gesture("/input/fader", "fader-1", "begin", Value::from_json(r#"{"value":0.0}"#)?).await?;
```

The router coalesces gesture moves: each flush (every 16 ms by default) sends the latest move of each moving gesture, so 240 Hz input reaches subscribers at about 60 Hz. Start and end always go through.

### Timeline

```javascript
// Keyframe times are microseconds from the start.
client.timeline('/lights/brightness', [
  { time: 0, value: 0.0 },
  { time: 1_000_000, value: 1.0, easing: 'ease-in' },
  { time: 4_000_000, value: 0.0, easing: 'ease-out' }
], { loop: false });

// Subscribers get a map and play it; the router does not.
client.on('/lights/brightness', (value) => {
  const timeline = timelineFrom(value); // { keyframes, loop, startTime? } or null
});
```

Easing types: `linear` (default), `ease-in`, `ease-out`, `ease-in-out`, `step`, `cubic-bezier` (with `bezier: [x1, y1, x2, y2]`). On the wire the PUBLISH value is `{keyframes: [{time, value, easing, bezier?}], loop, start_time?, duration?}`.

## Address System

### Path Format

- Forward-slash separated: `/lights/brightness`, `/sensors/room/1/temp`
- Must start with `/`
- Case-sensitive
- No trailing slash

### Wildcards

| Pattern | Matches |
|---------|---------|
| `/sensors/temperature` | Exact match only |
| `/sensors/*` | Any single level: `/sensors/humidity`, `/sensors/temp` |
| `/sensors/**` | Any depth: `/sensors/room/1/temp`, `/sensors/a/b/c` |

### Namespace Conventions

| Prefix | Protocol |
|--------|----------|
| `/osc/` | OSC bridge |
| `/midi/` | MIDI bridge |
| `/mqtt/` | MQTT bridge |
| `/artnet/` | Art-Net bridge |
| `/dmx/` | DMX bridge |
| `/sacn/` | sACN bridge |
| `/_e2e/` | E2E encryption (internal) |

### Auth Scope Format

`action:pattern` where action is `read`, `write`, `admin` or `federation`. A write scope can name the signal types it may write: `write[types]:pattern`, types separated by `|`.

```
read:/**                        # subscribe and get all paths
write:/lights/**                # write anything under /lights/ (and get it, but not subscribe)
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
    reconnect_interval=5000)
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

## State Operations

| Operation | JS | Python | Rust |
|-----------|----|----|------|
| Set | `client.set(addr, val)` | `client.set(addr, val)` | `client.set(addr, val).await?` |
| Set w/ TTL | `client.set(addr, val, { ttl: 60 })` | `client.set(addr, val, ttl=60)` | `client.set_with_ttl(addr, val, Ttl::Sliding(60)).await?` |
| Get | `await client.get(addr)` | `await client.get(addr)` | `client.get(addr).await?` |
| Cached | `client.cached(addr)` | `client.cached(addr)` | `client.cached(addr)` |

JS `set` is fire-and-forget (no await). Python `get` accepts `timeout=5.0`. Rust `cached` returns `Option<Value>`.

### Per-Message TTL

Values can be given a time-to-live (TTL) in seconds. Expired values are removed from router state and no longer delivered to late joiners.

| Mode | JS | Python | Rust | Behavior |
|------|-----|--------|------|----------|
| Sliding | `{ ttl: 60 }` | `ttl=60` | `Ttl::Sliding(60)` | Resets on each write |
| Absolute | `{ ttl: 60, absolute: true }` | `ttl=60, absolute=True` | `Ttl::Absolute(60)` | Counts from first write |
| Never | `{ ttl: 0 }` (default) | `ttl=0` (default) | `Ttl::Never` | No expiry |

Wire format: SET message flags byte, bit 4 (`has_ttl`). When set, a 4-byte TTL field (seconds, big-endian u32) follows the standard payload. Bit 5 indicates absolute mode.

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
client.subscribe("/sensors/**", |value, address| {
    println!("{}: {:?}", address, value);
}).await?;

client.unsubscribe("/sensors/**").await?;
```

### SubscribeOptions

| Option | Type | Description |
|--------|------|-------------|
| `maxRate` | number | Max callbacks per second (client-side throttle) |
| `epsilon` | number | Min numeric change to trigger callback |

## Bundles

Atomic message groups. All operations succeed or none. Always QoS 2 (Commit).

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

### Rust

```rust
use clasp_client::BundleMessage;

client.bundle(vec![
    BundleMessage::Set("/lights/r".into(), Value::Int(255)),
    BundleMessage::Emit("/cues/go".into(), Value::from_json(r#"{"scene":"finale"}"#)?),
]).await?;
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
| HTTP | `PUT /api/lights/on` | `/http/lights/on` | GET -> cached value, PUT -> Set, POST -> Event | `clasp bridge -b http -a 0.0.0.0:3000` |
| WebSocket | `{"address","value"}` | the given address | JSON -> Param | `clasp bridge -b websocket -a 0.0.0.0:8080` |
| Socket.IO | event name | `/socketio/{event}` | event -> Param (SET) | `clasp bridge -b socketio -a URL` |

The `clasp bridge` namespaces are fixed: `/osc`, `/midi`, `/mqtt`, `/artnet`, `/dmx`, `/sacn`, `/http`, `/ws` and `/socketio`. The relay's embedded MQTT and OSC servers are separate and take `--mqtt-namespace` and `--osc-namespace` (defaults `/mqtt` and `/osc`).

## Auth System

### Token Types

| Type | Prefix | Signing | Use Case |
|------|--------|---------|----------|
| CPSK | `cpsk_` | Pre-shared key | Register/login/guest |
| Capability | `cap_` | Ed25519 | Delegatable, offline-verifiable |
| Entity | `ent_` | Ed25519 | Device/service identity |

### CPSK Flow

```bash
# Register
curl -X POST http://localhost:7350/auth/register \
  -d '{"username":"alice","password":"secret","scopes":["read:/**","write:/app/alice/**"]}'
# Returns: { "token": "cpsk_..." }

# Login
curl -X POST http://localhost:7350/auth/login \
  -d '{"username":"alice","password":"secret"}'

# Guest (limited scopes)
curl -X POST http://localhost:7350/auth/guest \
  -d '{"scopes":["read:/**"]}'
```

Connect with token:

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('cpsk_a1b2c3...')
  .connect();
```

### Capability Tokens

Ed25519-signed, UCAN-style, delegatable. A token without an audience is a bearer token (presented, not delegated); one with `--audience <pubkey>` is a grant (delegated by that key, never presented). Relays verify every link of the chain.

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

Router never sees plaintext. Clients encrypt/decrypt locally.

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
await session.enableEncryption();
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

1. Alice publishes a signed announcement (ECDH pubkey, identity key) to `/_e2e/pubkey/alice`
2. Bob publishes his to `/_e2e/pubkey/bob`
3. Alice checks Bob's signature (and password proof in gated rooms), pins his identity key, derives a shared secret via ECDH
4. Alice seals the group key for Bob, signs it, EMITs to `/_e2e/keyex/bob`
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
    Authenticated,  // CPSK token required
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

**Transforms**: `identity`, `scale` (factor + offset), `clamp` (min/max), `threshold` (above/below output), `invert` (1.0 - input).

### Persistence

```bash
clasp-relay --journal /data/state.db
```

- Snapshots + append-only journal (SQLite)
- Clients can query history: `REPLAY` queries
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

- **mDNS**: `_clasp._tcp.local.` service; `clasp-router --announce` or Rust `ServiceAdvertiser` announces, Rust `Discovery` browses. `clasp-relay` does not announce.
- **UDP Broadcast**: port 7331, Rust `BroadcastResponder` and `Discovery` only
- **Rendezvous**: HTTP registry hosted by `clasp-relay --rendezvous-port 7340`; devices register through `POST /api/v1/register`

```javascript
import { discover } from '@clasp-to/sdk';
const routers = await discover({ rendezvousUrl: 'http://relay.example.com:7340', tag: 'production' });
```

## CLI Commands

| Command | Description | Key Flags |
|---------|-------------|-----------|
| `clasp server` | Debug listener, not a router (prints traffic). Use `clasp-relay` for a router | `-p` protocol (default quic), `-P` port, `-b` bind |
| `clasp pub <ADDR> <VAL>` | Send a SET (or an event with `--event`); VAL is JSON, else a string | `-s` server URL (default `ws://localhost:7330`, env `CLASP_ROUTER`), `--token` (env `CLASP_TOKEN`) |
| `clasp sub <PATTERN>` | Print `ADDRESS VALUE` per update until Ctrl-C | `-s` server URL, `--token` |
| `clasp osc` | Print OSC messages received (does not connect to a router) | `-p` port (default 9000) |
| `clasp mqtt` | Print MQTT messages received (does not connect to a router) | `-H` host, `-p` port, `--client-id` |
| `clasp http` | Debug HTTP server (does not connect to a router) | `-b` bind, `--base-path` |
| `clasp websocket` | Debug WebSocket endpoint (does not connect to a router) | `-m` mode (server/client) |
| `clasp bridge` | Run a protocol bridge against a router (osc, midi, artnet, sacn, dmx, mqtt, websocket, http, socketio) | `-b` protocol, `-a` addr, `-r` router, `--token`, `-o` key=value opts |
| `clasp key generate` | Ed25519 keypair | `-o` output file |
| `clasp key show <PATH>` | Show public key | `--format` hex/did |
| `clasp token create` | CPSK token | `-s` scopes, `-e` expires |
| `clasp token list` | List tokens | `--show-expired` |
| `clasp token revoke <TOKEN>` | Revoke token | |
| `clasp token cap create` | Capability token | `-k` key, `-s` scopes |
| `clasp token cap delegate` | Delegate cap | `-k` key, `-s` scopes |
| `clasp token cap verify` | Verify cap | `--trust-anchor` key |
| `clasp token entity keygen` | Entity keypair | `-t` type (device/user/service/router) |
| `clasp token entity mint` | Entity token | `-k` key |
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
               bit 5 timestamp present, bit 4 encrypted, bit 3 compressed,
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
| `0x03` | ANNOUNCE | S -> C | Signal namespace advertisement |
| `0x04` | FEDERATION_SYNC | S <-> S | Router-to-router federation sync |
| `0x10` | SUBSCRIBE | C -> S | Subscribe to a pattern (options include `resume`) |
| `0x11` | UNSUBSCRIBE | C -> S | Remove a subscription |
| `0x20` | PUBLISH | both | Event, stream, gesture or timeline data |
| `0x21` | SET | C -> S | Set a param value |
| `0x22` | GET | C -> S | Request a param value |
| `0x23` | SNAPSHOT | S -> C | Current state for a subscription's matching params |
| `0x24` | REPLAY | C -> S | Request a journal replay |
| `0x25` | LOGGED | S -> C | Event with its log sequence, for resumable subscriptions |
| `0x30` | BUNDLE | C -> S | Group of messages applied together |
| `0x40` | SYNC | S -> C | Clock synchronization |
| `0x41` | PING | both | Keepalive request |
| `0x42` | PONG | both | Keepalive response |
| `0x50` | ACK | S -> C | Acknowledgment (SET, and the end of a resumable catch-up) |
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
| `clasp-core` | Foundation | Types, codec, addressing | `Message`, `Value`, `SignalType`, `Address`, `ParamState`, `ConflictStrategy` | -- |
| `clasp-transport` | Networking | Network transports | `WebSocketTransport`, `QuicTransport`, `UdpTransport`, `SerialTransport`, `BleTransport` | `websocket`, `quic`, `udp`, `serial`, `ble` |
| `clasp-client` | Application | Async client | `Clasp`, `ClaspBuilder` | `p2p` |
| `clasp-router` | Application | Router impl | `Router`, `RouterConfig`, `RouterState` | -- |
| `clasp-bridge` | Networking | Protocol bridges | `Bridge`, `BridgeConfig`, `AddressMapping` | `osc`, `midi`, `artnet`, `dmx`, `sacn`, `mqtt`, `http`, `websocket` |
| `clasp-discovery` | Networking | Service discovery | `DiscoveryConfig`, `DiscoveryEvent` | -- |
| `clasp-embedded` | Standalone | no_std MCU client | `Client`, `Value`, `MiniRouter` | -- |
| `clasp-caps` | Extension | Ed25519 capability tokens | `CapabilityToken`, `CapabilityValidator` | -- |
| `clasp-registry` | Extension | Entity registry | `Entity`, `EntityStore`, `EntityValidator` | `sqlite` |
| `clasp-rules` | Extension | Rules engine | `Rule`, `RulesEngine`, `Trigger`, `RuleAction` | -- |
| `clasp-journal` | Extension | State persistence | `Journal`, `SqliteJournal`, `MemoryJournal` | `sqlite` |
| `clasp-federation` | Extension | Multi-router federation | `FederationManager`, `FederationConfig`, `FederationLink` | -- |
| `clasp-crypto` | Extension | E2E encryption | `E2ESession`, `CryptoClient`, `MemoryKeyStore`, `FileSystemKeyStore` | `client`, `fs-store` |
| `clasp-wasm` | Standalone | WebAssembly bindings | WASM client | `p2p` |

Typical `Cargo.toml` for a full application:

```toml
[dependencies]
clasp-router = "5.0"
clasp-bridge = { version = "5.0", features = ["osc", "midi", "artnet"] }
clasp-journal = { version = "5.0", features = ["sqlite"] }
clasp-rules = "5.0"
clasp-caps = "5.0"
clasp-crypto = { version = "5.0", features = ["client"] }
```

## Common Patterns

### Late-Joiner Sync

Clients receive a SNAPSHOT on connect with the current param values their token may read, and each SUBSCRIBE gets one for its pattern. No extra code needed: a `subscribe` callback is called once with the current value of each matching param, then on every change. After a reconnect it is called only for values that changed meanwhile.

```javascript
// Late joiner automatically gets current brightness
client.subscribe('/lights/brightness', (val, addr) => {
  updateUI(val); // called with the current value, then on changes
});
```

### Bridge Chaining

External protocol -> CLASP -> web UI:

```bash
# Terminal 1: Start router
clasp server

# Terminal 2: Bridge OSC into CLASP
clasp osc --port 9000 --namespace /osc

# Terminal 3: JS client subscribes to bridged signals
```

```javascript
client.subscribe('/osc/**', (addr, val) => {
  console.log('OSC signal:', addr, val);
});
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

// All set/emit within /rooms/private/** are now encrypted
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

client.onReconnect(() => {
  console.log('Reconnected -- subscriptions auto-restored, fresh snapshot received');
});
```

```rust
let client = ClaspBuilder::new("ws://localhost:7330")
    .name("Resilient App")
    .reconnect(true)
    .reconnect_interval(3000)
    .connect()
    .await?;
```

On reconnect, all subscriptions are re-established and the router sends a fresh SNAPSHOT.
