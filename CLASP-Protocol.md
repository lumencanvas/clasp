# CLASP Protocol Specification

> [!IMPORTANT]
> This is the original design document, kept for its reasoning. Parts of it were never built or have changed; those parts say so, and the code samples use the current APIs. The protocol as implemented is in the [Wire Protocol Specification](docs/reference/protocol-spec.md).

**Creative Low-Latency Application Streaming Protocol**

**Status**: Original design document (see the note above)  
**Author**: Developed for LumenCanvas and the creative tools community  
**License**: CC0 1.0 Universal (Public Domain)

> CLASP uses a compact binary encoding. A SET of a number is 16 bytes plus its address,
> framing included: 30 bytes for `/lumen/opacity`.
> Decoders support both binary encoding (default) and MessagePack (legacy compatibility).

---

# Explain Like I'm 5

**What is CLASP?**

Imagine you have a bunch of toys that can talk to each other: your keyboard, your lights, your tablet with cool visuals, and your computer. Right now, each toy speaks a different language. Your keyboard speaks "MIDI" (invented in 1983, before your parents were probably using computers!). Your lights might speak "DMX" or "Art-Net." Your tablet app probably speaks "WebSocket JSON" or something custom.

CLASP is like giving all your toys a universal translator. But it's even better: it's a NEW language that's smarter than all the old ones. It remembers things (like "the brightness is currently 50%"), it's super fast (faster than you can blink), it works on WiFi, wired internet, or even Bluetooth, and it keeps secrets safe (so bad guys can't mess with your light show).

**Why should I care?**

- **If you make music**: Your instruments will talk to your lights and visuals automatically, in perfect sync
- **If you do projection mapping** (like LumenCanvas): Control everything from one place, even across the internet
- **If you build things**: One protocol to learn instead of five. Works on tiny $5 chips and big servers
- **If you just want stuff to work**: Plug it in, it finds other devices automatically, done

**The magic ingredients:**

1. **Signals**: Not just messages, but signals with meaning: "this is a button press" vs "this is a fader position" vs "this is a timeline of changes"
2. **Discovery**: Devices find each other automatically (like how your phone finds WiFi networks)
3. **State**: Remembers what things are set to, so if you disconnect and reconnect, you don't lose everything
4. **Timing**: Everyone shares one clock, so changes can be scheduled to happen together, even across the internet
5. **Security**: Encrypted and permission-based, so only the right people can control the right things
6. **Bridges**: Speaks the old languages too (MIDI, OSC, DMX), so your existing gear still works

---

# Part 0: Self-Critique of CLASP v1 and Research Findings

Before presenting the improved specification, here's honest analysis of what I got wrong in v1 and what the research revealed:

## What v1 Got Wrong

### 1. Discovery Was Underspecified
v1 mentioned mDNS in passing but didn't detail the discovery flow. Real-world deployment requires:
- Service type definitions
- Fallback when mDNS fails (corporate networks often block it)
- Cloud rendezvous for WAN discovery
- Browser-based discovery (browsers can't do mDNS natively)

### 2. P2P Was Missing
v1 focused on client-server. But creative tools often need true peer-to-peer:
- Two laptops jamming together
- Multiple projection systems coordinating
- WebRTC DataChannel offers sub-10ms latency but has NAT traversal complexity

### 3. Embedded Was Underthought  
Claiming "ESP32-friendly" while specifying 256-byte addresses and complex type systems was naive. Research shows:
- OSC's string addresses are a real problem on embedded
- RTP-MIDI proves recovery journals add significant complexity
- 4KB RAM is tight; every byte matters

### 4. No API Design
A protocol without a good API is just a spec document that collects dust. MIDI 2.0's slow adoption proves this: great spec, poor developer experience.

### 5. State Conflict Resolution Was Handwavy
"CRDT-ish" isn't a specification. Multi-controller scenarios need actual algorithms, not buzzwords.

## What Research Revealed

### Successes to Learn From

| Protocol | What Works | Why |
|----------|------------|-----|
| **MIDI** | Ubiquity, simplicity | 7-bit values are limiting but dead simple to implement |
| **OSC** | Flexible addressing | Human-readable paths work well for rapid prototyping |
| **WebRTC** | NAT traversal, encryption | ICE/STUN/TURN solved hard problems |
| **mDNS/Bonjour** | Zero-config discovery | Just works on LANs |
| **sACN** | Multicast efficiency | Subscribing to specific universes scales better than broadcast |
| **QUIC** | No head-of-line blocking | UDP with reliability done right |
| **MIDI 2.0** | Bidirectional, profiles | Auto-configuration is the future |

### Failures to Avoid

| Protocol | What Fails | Why |
|----------|------------|-----|
| **OSC** | No standard namespaces | Every app invents its own addresses |
| **OSC** | String parsing overhead | 30-50% CPU on embedded just parsing addresses |
| **Art-Net** | Broadcast by default | Network congestion at scale |
| **RTP-MIDI** | Journal complexity | Recovery journals are complex and add latency |
| **MIDI 1.0** | Unidirectional | Can't query device capabilities |
| **Custom WebSocket JSON** | No semantics | Just bytes with no meaning |

### Key Insights

1. **mDNS works on LAN but fails in enterprise**: Need fallback mechanisms
2. **WebRTC DataChannel achieves 1-10ms latency**: Worth the NAT traversal complexity
3. **QUIC's connection migration survives IP changes**: Critical for mobile
4. **MIDI 2.0's Property Exchange uses JSON**: Metadata doesn't need binary efficiency
5. **sACN's multicast subscription model scales**: Devices should opt-in to streams
6. **WiFi jitter kills musical timing**: Need jitter buffers and timestamp scheduling

---

# Part 1: Design Principles (Revised)

## 1.1 Core Principles

1. **Transport-Agnostic, Universally Compatible**
   CLASP is transport-agnostic by design. The protocol works over any byte transport: WebSocket, WebRTC, QUIC, UDP, Bluetooth LE, Serial, or custom transports. For interoperability, WebSocket is the recommended baseline (browsers can use it, and it's universally available). WebRTC DataChannel offers lower latency for P2P. Constrained devices may use UDP or BLE exclusively.

2. **Progressive Enhancement**  
   Simple things MUST be simple:
   - Hello → Send message → Done (3 lines of code)
   - Complex features (encryption, discovery, state sync) are opt-in

3. **Semantic Signals, Not Just Bytes**  
   The protocol knows the difference between:
   - A button press (Event)
   - A fader position (Param with state)
   - A gesture (Stream with phases)
   - An automation lane (Timeline)

4. **Discovery Is First-Class**  
   Finding devices shouldn't require configuration. But when auto-discovery fails, manual config MUST be possible.

5. **State Is Truth**  
   Parameters have authoritative values with revision numbers. "What is the current brightness?" always has an answer.

6. **Timing Is Deterministic**  
   Bundles can be scheduled for future execution. Clock sync is built-in, not bolted-on.

7. **Security Without Ceremony**  
   Encrypted by default, but local development doesn't require certificates. (As built, a relay starts without TLS or auth, and a few flags turn them on.)

8. **Legacy Is Respected**  
   MIDI, OSC, DMX bridges are defined in the spec, not afterthoughts.

## 1.2 Non-Goals

- **Not a media transport**: CLASP carries control signals, not audio/video streams
- **Not a file format**: Show files and presets are application-level concerns
- **Not a UI specification**: How controls are displayed is up to applications

---

# Part 2: Transport Layer

## 2.1 Transport Agnosticism

CLASP is designed to be **transport-agnostic**. The protocol defines a binary frame format that can be carried over any byte-oriented transport. The frame format makes no assumptions about:
- Packet ordering (frames carry no sequence number; params carry revisions)
- Reliability (QoS levels label each frame; the router does not resend a frame a client missed)
- Connection semantics (stateless frames)
- MTU size (length-prefixed, max 65KB)

### 2.1.1 Supported Transports

| Transport | Characteristics | Best For |
|-----------|-----------------|----------|
| **WebSocket** | Stream-based, universal browser support | Web apps, cross-platform baseline |
| **WebRTC DataChannel** | P2P, configurable reliability, NAT traversal | Low-latency P2P, gaming |
| **QUIC** | Multiplexed streams, connection migration | Mobile apps, unreliable networks |
| **UDP** | Minimal overhead, broadcast capable | LAN devices, embedded systems |
| **BLE** | Wireless, low power | Battery-powered controllers |
| **Serial** | Direct hardware, lowest latency | Hardware integration, DMX |

### 2.1.2 Interoperability Recommendation

For maximum interoperability, implementations SHOULD support WebSocket as a common denominator. This enables:
- Browser clients to connect
- Any two CLASP devices to communicate
- Easy debugging with standard tools

However, **WebSocket is NOT architecturally required**. An embedded device speaking only UDP is a valid CLASP implementation. A BLE controller is a valid CLASP implementation. The protocol doesn't care how bytes arrive, only that they're valid CLASP frames.

## 2.2 Frame Format (Revised for Simplicity)

CLASP uses a minimal binary frame format optimized for parsing efficiency:

```
┌─────────────────────────────────────────────────────────────────┐
│ Byte 0:     Magic (0x53 = 'S')                                  │
│ Byte 1:     Flags                                               │
│             [7:6] QoS (00=fire, 01=confirm, 10=commit, 11=rsv)  │
│             [5]   Timestamp present                             │
│             [4]   Encrypted                                     │
│             [3]   Compressed                                    │
│             [2:0] Encoding (000=msgpack/legacy, 001=binary/default) │
│ Byte 2-3:   Payload Length (uint16 big-endian, max 65535)       │
├─────────────────────────────────────────────────────────────────┤
│ [If timestamp flag] Bytes 4-11: Timestamp (uint64 µs)           │
├─────────────────────────────────────────────────────────────────┤
│ Payload (binary encoding or MessagePack for legacy compatibility) │
└─────────────────────────────────────────────────────────────────┘
```

**Total overhead**: 4 bytes minimum, 12 bytes with timestamp.

### 2.2.1 Payload Encoding

**Compact Binary (Default)**: encoding bits `001`:

CLASP uses positional binary encoding for maximum efficiency:

```
SET message (12 bytes plus the address for a number, before the 4-byte frame header):
┌──────────┬──────────┬────────────┬─────────┬──────────┬──────────┬──────────┐
│ MsgType  │ Flags    │ AddrLen    │ Address │ Value    │ [Rev]    │ [TTL]    │
│ 0x21     │ vtype+fl │ u16        │ UTF-8   │ encoded  │ u64?     │ u32?     │
└──────────┴──────────┴────────────┴─────────┴──────────┴──────────┴──────────┘

Flags byte: [7] has_revision [6] lock [5] unlock [4] has_ttl [3:0] value_type
Value types: 0x00=null, 0x01=bool, 0x05=i64, 0x07=f64, 0x08=string, 0x09=bytes, 0x0A=array, 0x0B=map
```

**MessagePack (Legacy)**: encoding bits `000`:

Still supported for backward compatibility. Decoders auto-detect based on
first payload byte: MessagePack map prefix (0x80-0x8F, 0xDE, 0xDF) indicates MessagePack encoding.

### 2.2.2 Why Binary Encoding?

CLASP uses compact binary encoding instead of MessagePack because:

1. **Smaller**: a SET is at least 40% smaller than with MessagePack and named keys (a codec test checks this)
2. **Faster to encode and decode**: no key names to write or look up
3. **Still debuggable**: Simple byte layout, no schema files needed

### 2.2.3 Embedded Optimization

For severely constrained devices (< 8KB RAM), a "Lite" profile was planned (it was never built; see `clasp-embedded` and the Arduino library in Part 13 for what exists):

- Fixed 2-byte addresses (numeric IDs instead of paths)
- No compression
- No encryption
- UDP only

Lite devices can communicate with full CLASP via a bridge.

## 2.3 WebSocket Specifics

- URI: `wss://host:port` or `ws://host:port` (dev only). The router accepts any path, so `/clasp` works too
- Subprotocol: `clasp` (binary encoding is default, MessagePack accepted for compatibility)
- Binary mode only (no text frames)
- Ping/Pong: WebSocket native ping/pong for keepalive. The router pings a session that has been idle for its session timeout and closes it if there is no answer

```javascript
const ws = new WebSocket('wss://localhost:7330/clasp', 'clasp');
ws.binaryType = 'arraybuffer';
```

## 2.4 WebRTC DataChannel Specifics

For P2P connections:

```javascript
const dc = peerConnection.createDataChannel('clasp', {
  ordered: false,      // Allow out-of-order for streams
  maxRetransmits: 0    // No retransmits for Q0 (fire)
});
```

For reliable messages (Q1/Q2), create a second channel:
```javascript
const dcReliable = peerConnection.createDataChannel('clasp-reliable', {
  ordered: true
});
```

**ICE/STUN/TURN**: Use standard WebRTC infrastructure. CLASP doesn't define signaling; use whatever works (WebSocket signaling server, manual SDP exchange, etc.)

---

# Part 3: Discovery

## 3.1 Discovery Mechanisms

CLASP defines three discovery mechanisms in priority order:

### 3.1.1 mDNS (LAN Auto-Discovery)

Service type: `_clasp._tcp.local`

`clasp-router --announce` advertises it (`clasp-relay` does not), and the Rust crate `clasp-discovery` browses for it.

TXT records:
```
version=2
name=LumenCanvas Studio
features=psetg      (p=Param, s=Stream, e=Event, t=Timeline, g=Gesture)
ws=7330             (WebSocket port)
```

Example using avahi/Bonjour:
```
LumenCanvas._clasp._tcp.local. 
  TXT "version=2" "name=LumenCanvas Studio" "features=psetg" "ws=7330"
  SRV 0 0 7330 studio.local.
  A 192.168.1.42
```

### 3.1.2 UDP Broadcast (LAN Fallback)

When mDNS is unavailable (common in enterprise networks):

- Port: 7331
- Broadcast address: 255.255.255.255 or subnet broadcast
- Message: `HELLO` packet (defined in §5.1)

Devices respond with `WELCOME` via unicast to the sender. The discovering client then connects over WebSocket on port 7330 of the address that answered. As built, `clasp-discovery` sends the broadcast and reads the answers, but no CLASP router answers it yet.

### 3.1.3 Rendezvous Server (WAN Discovery)

For internet-connected devices, a simple rendezvous protocol:

```
POST /api/v1/register
{
  "name": "LumenCanvas Studio",
  "publicKey": "base64...",
  "features": ["param", "stream", "event"],
  "endpoints": {
    "ws": "wss://studio.example.com:7330/clasp"
  }
}

GET /api/v1/discover?tag=lumen
[
  {
    "name": "LumenCanvas Studio",
    "publicKey": "base64...",
    "endpoints": { ... }
  }
]
```

**Note**: `clasp-relay` serves this API when started with `--rendezvous-port`, and `DELETE /api/v1/unregister/{id}` and `POST /api/v1/refresh/{id}` need the secret returned at registration. With auth on, register and discover need a token.

## 3.2 Browser Discovery Limitations

Browsers cannot:
- Perform mDNS queries
- Send UDP broadcasts
- Listen on ports

**Solution**: Browser clients connect to a known WebSocket endpoint (configured by user or scanned via QR code). That endpoint can relay discovery information.

## 3.3 Discovery Flow Diagram

```
┌──────────────┐     mDNS Query     ┌──────────────┐
│   Browser    │ ────────────────X  │              │ (browsers can't mDNS)
│   Client     │                    │    CLASP     │
│              │     WebSocket      │    Device    │
│              │ ◄─────────────────►│              │
└──────────────┘                    └──────────────┘
       │                                   │
       │  Manual Config / QR Code          │ mDNS Announce
       │  (wss://...)                       ▼
       │                            ┌──────────────┐
       │                            │   Native     │
       │                            │   Client     │
       │                            └──────────────┘
       │                                   │
       │                                   │ mDNS Query
       │                                   ▼
       │                            (auto-discovers device)
```

---

# Part 4: Signal Types (Refined)

## 4.1 Signal Type Overview

CLASP distinguishes signal types at the protocol level. This isn't metadata: it affects routing, storage, reliability, and UI behavior.

| Type | Purpose | Default QoS | State? | Coalesce? |
|------|---------|-------------|--------|-----------|
| **Param** | Authoritative values | Confirm | Yes | Last value |
| **Event** | Triggers | Confirm | No | Never |
| **Stream** | High-rate data | Fire | No | Recent values |
| **Gesture** | Phased input | Fire | Phase only | By ID |
| **Timeline** | Time-indexed automation | Commit | No | Never |

## 4.2 Param (State with Conflict Resolution)

Params are the core state primitive. Every Param has:

```javascript
{
  address: "/lumen/scene/0/layer/3/opacity",
  value: 0.75,
  revision: 42,           // Monotonic version
  writer: "session:abc",  // Who wrote it
  timestamp: 1704067200,  // When (µs since session start)
  meta: {                 // Optional metadata
    unit: "normalized",
    range: [0, 1],
    default: 1.0
  }
}
```

### 4.2.1 Conflict Resolution Strategies

When two clients write simultaneously:

| Strategy | Behavior | Use Case |
|----------|----------|----------|
| `lww` | Last-Write-Wins (by arrival at the router) | Default. Simple. |
| `max` | Keep maximum value | Meters, levels |
| `min` | Keep minimum value | Limits |
| `lock` | First writer holds lock | Exclusive control |
| `merge` | Application-defined merge | Complex objects |

As built, a SET cannot choose a strategy. The router stores every param with `lww`, and a SET with `lock` takes the lock described below. The other strategies exist on `clasp_core::state::ParamState` (`with_strategy`) for Rust code that keeps its own state.

### 4.2.2 Lock Strategy Details

For `lock` strategy:

```javascript
// Request lock
SET { address: "/mixer/fader/1", value: 0.5, lock: true }

// Server response if lock granted (only to a client whose HELLO did not list `noack`)
ACK { address: "/mixer/fader/1", revision: 7 }

// Server response if lock denied (the holder is not named)
ERROR { code: 401, message: "Parameter is locked by another session" }

// Release lock (only the holder can)
SET { address: "/mixer/fader/1", value: 0.5, unlock: true }
```

A lock also ends when the session that holds it ends.

## 4.3 Event (Triggers)

Events are ephemeral: they happen and are gone.

```javascript
{
  address: "/lumen/cue/fire",
  payload: { cue: "intro", transition: "fade" },
  timestamp: 1704067200
}
```

Events MUST be delivered (QoS Confirm by default) but are not stored.

## 4.4 Stream (High-Rate Data)

Streams are for continuous data where occasional packet loss is acceptable.

```javascript
{
  address: "/controller/fader/1",
  samples: [0.50, 0.52, 0.55, 0.58],  // Batched samples
  rate: 60,                            // Hz
  timestamp: 1704067200                // Timestamp of first sample
}
```

### 4.4.1 Stream Subscription Options

```javascript
SUBSCRIBE {
  address: "/controller/fader/*",
  type: "stream",
  options: {
    maxRate: 30,        // Downsample to 30Hz
    epsilon: 0.01,      // Only send if change > 1%
    window: 100         // Buffer 100ms of samples (not implemented)
  }
}
```

The router honors `maxRate` and `epsilon`; it ignores `window`.

## 4.5 Gesture (Phased Input)

Gestures are streams with semantic phases, designed for touch/pen/motion input.

```javascript
{
  address: "/input/touch",
  id: 1,                // Stable ID for this gesture
  phase: "move",        // "start" | "move" | "end" | "cancel"
  payload: {
    position: [0.5, 0.3],
    pressure: 0.8
  },
  timestamp: 1704067200
}
```

**Coalescing**: Routers MAY coalesce `move` phases (keeping only most recent) to reduce bandwidth. `start` and `end` are never coalesced.

## 4.6 Timeline (Automation)

Timelines are time-indexed sequences for automation, cues, and scheduling.

A timeline is a PUBLISH with signal type Timeline whose value is a map:

```javascript
{
  keyframes: [
    { time: 0, value: 1.0, easing: "linear" },
    { time: 1000000, value: 0.0, easing: "ease-out" }  // 1 second
  ],
  loop: false,
  start_time: 1704067200000000  // optional: router clock, microseconds
}
```

Timelines are immutable once published. To modify, publish a new timeline. The router forwards a timeline and does not store it; subscribers play it.

---

# Part 5: Messages

## 5.1 Message Catalog

| Message | Code | Direction | Description |
|---------|------|-----------|-------------|
| `HELLO` | 0x01 | Client→Server | Connection initiation |
| `WELCOME` | 0x02 | Server→Client | Connection accepted |
| `ANNOUNCE` | 0x03 | Both | Capability advertisement |
| `SUBSCRIBE` | 0x10 | Client→Server | Subscribe to pattern |
| `UNSUBSCRIBE` | 0x11 | Client→Server | Unsubscribe |
| `PUBLISH` | 0x20 | Both | Send signal (Event/Stream/Gesture) |
| `SET` | 0x21 | Both | Set Param value |
| `GET` | 0x22 | Client→Server | Request current value |
| `SNAPSHOT` | 0x23 | Server→Client | Current state dump |
| `BUNDLE` | 0x30 | Both | Atomic message group |
| `SYNC` | 0x40 | Both | Clock synchronization |
| `PING` | 0x41 | Both | Keepalive |
| `PONG` | 0x42 | Both | Keepalive response |
| `ACK` | 0x50 | Both | Acknowledgment |
| `ERROR` | 0x51 | Both | Error response |
| `QUERY` | 0x60 | Client→Server | Introspection |
| `RESULT` | 0x61 | Server→Client | Query response |

## 5.2 HELLO / WELCOME

### HELLO (Client → Server)

```javascript
{
  type: "HELLO",
  version: 1,
  name: "LumenCanvas Controller",
  features: ["param", "event", "stream"],
  capabilities: {
    encryption: true,
    compression: "lz4"
  }
}
```

### WELCOME (Server → Client)

```javascript
{
  type: "WELCOME",
  version: 1,
  session: "abc123",       // Assigned session ID
  name: "LumenCanvas Studio",
  features: ["param", "event", "stream", "timeline"],
  time: 1704067200000000,  // Server time (µs since the Unix epoch)
  token: "bearer:xyz..."   // Optional (the router does not send one)
}
```

## 5.3 ANNOUNCE

Nodes advertise their signals:

```javascript
{
  type: "ANNOUNCE",
  namespace: "/lumen",
  signals: [
    {
      address: "/lumen/scene/*/layer/*/opacity",
      type: "param",
      datatype: "f32",
      access: "rw",
      meta: {
        unit: "normalized",
        range: [0, 1],
        default: 1.0
      }
    },
    {
      address: "/lumen/cue/*",
      type: "event",
      access: "w"
    }
  ]
}
```

## 5.4 SUBSCRIBE / UNSUBSCRIBE

```javascript
{
  type: "SUBSCRIBE",
  id: 1,                    // Subscription ID (for unsubscribe)
  pattern: "/lumen/scene/*/layer/*/opacity",
  types: ["param"],         // Filter by signal type
  options: {
    maxRate: 30,
    epsilon: 0.01,
    history: 1              // Not implemented: the router sends current values in a SNAPSHOT
  }
}
```

```javascript
{
  type: "UNSUBSCRIBE",
  id: 1
}
```

## 5.5 SET / GET / SNAPSHOT

### SET
```javascript
{
  type: "SET",
  address: "/lumen/scene/0/layer/3/opacity",
  value: 0.75,
  revision: 41,  // Optional: expected revision (optimistic lock)
  lock: false    // Optional: request exclusive lock
}
```

### GET
```javascript
{
  type: "GET",
  address: "/lumen/scene/0/layer/3/opacity"
}
```

An address with no value gets no reply unless the client's HELLO listed the `notfound` feature; then the router answers with ERROR 201 (`AddressNotFound`) carrying the address, and the client fails that GET at once instead of waiting out its timeout.

### SNAPSHOT (Response to GET or on connect)
```javascript
{
  type: "SNAPSHOT",
  params: [
    {
      address: "/lumen/scene/0/layer/3/opacity",
      value: 0.75,
      revision: 42
    },
    // ... more params
  ]
}
```

## 5.6 BUNDLE

Atomic group of messages with optional scheduled execution. The router checks every message (scopes, write rules) before applying any, and refuses the whole bundle if one fails. A SET the state store then refuses (a lock, a revision) gets its own ERROR, and the rest still apply.

```javascript
{
  type: "BUNDLE",
  timestamp: 1704067300,  // Optional: execute at this time
  messages: [
    { type: "SET", address: "/light/1/intensity", value: 1.0 },
    { type: "SET", address: "/light/2/intensity", value: 0.0 },
    { type: "PUBLISH", address: "/cue/fire", payload: { id: "intro" } }
  ]
}
```

## 5.7 SYNC (Clock Synchronization)

Uses NTP-like algorithm:

```
Client                              Server
  │                                    │
  │── SYNC { t1: T1 } ────────────────►│
  │                                    │ (receives at T2)
  │◄── SYNC { t1:T1, t2:T2, t3:T3 } ───│ (sends at T3)
  │                                    │
  │ (receives at T4)                   │
```

Offset calculation:
```
roundTrip = (T4 - T1) - (T3 - T2)
offset = ((T2 - T1) + (T3 - T4)) / 2
```

## 5.8 ERROR

```javascript
{
  type: "ERROR",
  code: 403,
  message: "Permission denied",
  address: "/lumen/admin/config",
  correlationId: 42  // Optional: relates to request
}
```

Error codes:
- 100-199: Protocol errors
- 200-299: Address errors
- 300-399: Permission errors
- 400-499: State errors
- 500-599: Server errors

---

# Part 6: Data Types

## 6.1 Scalar Types (Binary Encoding)

Bytes count the type code and the data.

| Type | Code | Bytes | Description |
|------|---------|-------|-------------|
| `null` | 0x00 | 1 | No value |
| `bool` | 0x01 | 2 | One byte, 0 = false, 1 = true |
| `i8` | 0x02 | 2 | Signed 8-bit (decoded only) |
| `i16` | 0x03 | 3 | Signed 16-bit, big-endian (decoded only) |
| `i32` | 0x04 | 5 | Signed 32-bit, big-endian (decoded only) |
| `i64` | 0x05 | 9 | Signed 64-bit, big-endian |
| `f32` | 0x06 | 5 | 32-bit float, big-endian (decoded only) |
| `f64` | 0x07 | 9 | 64-bit float, big-endian |
| `str` | 0x08 | 3+ | Length-prefixed UTF-8 (u16 + bytes) |
| `bin` | 0x09 | 3+ | Length-prefixed binary (u16 + bytes) |
| `array` | 0x0A | 3+ | Count-prefixed (u16 + items, each with its type code) |
| `map` | 0x0B | 3+ | Count-prefixed (u16 + pairs of a string key and a typed value) |

Encoders write every integer as `i64` and every float as `f64`; decoders also read the narrower codes.

## 6.2 Creative Primitives (Extension Types)

Extension types for creative data were planned (used in arrays). They were not built: the codec has no such codes, so send a vector or color as an array or a map.

| Type | Ext Code | Encoding | Description |
|------|----------|----------|-------------|
| `vec2` | 0x10 | 8 bytes (f32×2) | 2D vector |
| `vec3` | 0x11 | 12 bytes (f32×3) | 3D vector |
| `vec4` | 0x12 | 16 bytes (f32×4) | 4D vector |
| `color` | 0x13 | 4 bytes (u8×4) | RGBA color |
| `colorf` | 0x14 | 16 bytes (f32×4) | RGBA float |
| `mat3` | 0x15 | 36 bytes (f32×9) | 3×3 matrix |
| `mat4` | 0x16 | 64 bytes (f32×16) | 4×4 matrix |

## 6.3 Composite Types

Arrays and maps use length-prefixed encoding:

```javascript
// Array (type 0x0A, then u16 count, then typed elements)
[0.5, 0.3, 0.8]

// Map (type 0x0B, then u16 count, then key-value pairs)
{ x: 0.5, y: 0.3, pressure: 0.8 }
```

---

# Part 7: Security

## 7.1 Security Modes

| Mode | Use Case | Requirements |
|------|----------|--------------|
| **Open** | Development, trusted LAN | None |
| **Encrypted** | Production | TLS for WebSocket, QUIC and MQTT; DTLS for WebRTC DataChannel |
| **Authenticated** | Multi-user | Encrypted + tokens with scopes |

## 7.2 Encryption

For WebSocket: Use WSS (TLS 1.3).

For WebRTC DataChannel: DTLS (built into WebRTC). The raw UDP, TCP and serial transports are not encrypted.

For native QUIC: TLS 1.3 is mandatory.

## 7.3 Tokens and Scopes

The design called for JSON Web Tokens with value and rate constraints. That was not built. A client sends a token in HELLO, and the router turns it into scopes of the form `action:pattern`, with the actions `read`, `write`, `admin` and `federation`:

```
read:/lumen/**
write:/lumen/scene/*/layer/*/opacity
write[param]:/mixer/**
```

| Prefix | Kind | Made by |
|--------|------|---------|
| `cpsk_` | Random token the router keeps in memory | `clasp token create`, or the relay's `/auth/register`, `/auth/login` and `/auth/guest` |
| `rtk_` | Signed relay token (Ed25519) | The same relay endpoints, on a relay started with `--token-signing-key` |
| `cap_` | Capability token (Ed25519); each delegation can only narrow its scopes | `clasp token cap create` and `clasp token cap delegate` |
| `ent_` | Entity token for a device or service in the relay's registry | `clasp token entity mint` |

Tokens carry no value or rate constraints. A relay limits each session's rate with `--rate-limit`, and its app config write rules check writes against the writer's identity and stored state. See [Auth](docs/auth/README.md).

## 7.4 Pairing (Zero-Config Security)

Planned for local/studio setups without PKI, and not built:

1. Server displays 6-digit code
2. Client enters code (or scans QR)
3. Shared secret derived from code
4. Session established with full encryption

---

# Part 8: Bridges

## 8.1 Bridge Architecture

Bridges are CLASP nodes that translate legacy protocols:

```
┌─────────────────────────────────────────────────────────────┐
│                    CLASP Router                        │
│                                                             │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────┐   │
│  │  MIDI    │  │   OSC    │  │   DMX    │  │ Art-Net  │   │
│  │  Bridge  │  │  Bridge  │  │  Bridge  │  │  Bridge  │   │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘  └────┬─────┘   │
└───────│─────────────│─────────────│─────────────│─────────┘
        │             │             │             │
        ▼             ▼             ▼             ▼
   ┌─────────┐   ┌─────────┐   ┌─────────┐   ┌─────────┐
   │  MIDI   │   │   OSC   │   │   DMX   │   │ Art-Net │
   │ Devices │   │  Apps   │   │Fixtures │   │  Nodes  │
   └─────────┘   └─────────┘   └─────────┘   └─────────┘
```

## 8.2 MIDI Bridge Mapping

```
MIDI → CLASP
─────────────────
Note On/Off     → /midi/{device}/ch/{ch}/note       Event { note, velocity, on }
CC              → /midi/{device}/ch/{ch}/cc/{num}   Param 0 to 127
Pitch Bend      → /midi/{device}/ch/{ch}/bend       Param (-8192 to 8191)
Program Change  → /midi/{device}/ch/{ch}/program    Event, payload the program number
Clock           → /midi/{device}/clock              Event (24 PPQ)
Start/Stop      → /midi/{device}/transport          Event, payload "start", "stop" or "continue"
```

`{device}` is the bridge's device name (`default` unless set) and `{ch}` is 0 to 15.

## 8.3 OSC Bridge Mapping

Direct path mapping:

```
OSC /synth/osc1/cutoff ,f 0.5
  → CLASP SET /osc/synth/osc1/cutoff 0.5

OSC Bundle [timetag]
  → CLASP BUNDLE { timestamp: timetag, messages: [...] }
```

Type mapping:
- OSC int32, int64 → CLASP integer
- OSC float32, double → CLASP float
- OSC string → CLASP str
- OSC blob → CLASP bin
- OSC bool, nil → CLASP bool, null
- OSC timetag → CLASP bundle timestamp (NTP seconds since 1900 become Unix microseconds; "immediately" means no timestamp)
- Several arguments → CLASP array

## 8.4 DMX/Art-Net/sACN Bridge Mapping

```
DMX Universe 1, Channel 47 = 255
  → CLASP SET /dmx/1/47 255

Art-Net Universe 0x12 (net 0, subnet 1, universe 2), Channel 1-512
  → CLASP /artnet/18/{channel} Param 0 to 255

sACN Universe 100, Channel 1-512
  → CLASP /sacn/100/{channel} Param 0 to 255
```

The DMX bridge only sends: a SET to `/dmx/{universe}/{channel}` goes out on the USB interface for that universe.

## 8.5 Bridge Announcements

The design had bridges identify themselves with `bridge` metadata. The bridges in `clasp-bridge` do not send ANNOUNCE yet:

```javascript
{
  type: "ANNOUNCE",
  namespace: "/midi/launchpad",
  meta: {
    bridge: true,
    protocol: "midi",
    device: "Novation Launchpad X",
    bidirectional: true
  },
  signals: [...]
}
```

---

# Part 9: Timing

## 9.1 Time Model

All timestamps are 64-bit unsigned integers representing microseconds since:
- **Session time**: Microseconds since session start (for relative timing)
- **Unix time**: Microseconds since 1970-01-01 (for absolute timing)

Session time was planned for live performance (avoids UTC issues). The router uses Unix time on its own clock: WELCOME carries it, and clients keep an offset to it (`time()` in the JS client).

## 9.2 Clock Synchronization

SYNC messages establish clock offset (see §5.7). Clients SHOULD sync every 30 seconds.

Quality metrics:
- **Offset**: Estimated clock difference
- **RTT**: Round-trip time
- **Jitter**: RTT variance over last 10 samples

## 9.3 Scheduled Bundles

Bundles with timestamps execute at the specified time:

```javascript
{
  type: "BUNDLE",
  timestamp: serverTime + 100000,  // 100ms in future
  messages: [
    { type: "SET", address: "/light/1/intensity", value: 1.0 },
    { type: "SET", address: "/light/2/intensity", value: 0.0 }
  ]
}
```

The router holds a bundle whose timestamp (microseconds since the Unix epoch, on the router's clock) is in the future and applies it then. A bundle may be at most an hour ahead, a session may have 256 waiting (about 1 MiB), and they are dropped when the session ends. How close to its time a bundle runs depends on the router host's timers; no tolerance is guaranteed.

## 9.4 Jitter Buffer

For high-rate streams over WiFi/WAN, receivers SHOULD implement a jitter buffer:

```
Jitter Buffer: 20-50ms
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
  │ Packets arrive with jitter
  ▼
┌─────────────────────────────┐
│ Buffer: 20ms of samples     │
└─────────────────────────────┘
  │
  ▼
  Smooth output at configured rate
```

---

# Part 10: High-Level API Design

The design sketched one API for every language. The clients that exist follow it closely; the samples below use their real names. Each SDK guide in `docs/sdk/` has the full API.

## 10.1 Design Philosophy

The API should make simple things trivial:

```javascript
// A few lines
const sf = await new ClaspBuilder('wss://localhost:7330').connect();
sf.on('/lumen/scene/*/layer/*/opacity', (value, address) => console.log(address, value));
sf.set('/lumen/scene/0/layer/0/opacity', 0.5);
```

## 10.2 JavaScript API (Browser + Node)

`@clasp-to/core` 4.4.0. In a page without a bundler, the script tag build gives the global `CLASP` (`CLASP.Clasp`, `CLASP.ClaspBuilder`).

### Connection

```javascript
import { Clasp, ClaspBuilder } from '@clasp-to/core';

// Simple connection
const sf = new Clasp('wss://localhost:7330');
await sf.connect();

// With options
const sf = await new ClaspBuilder('wss://localhost:7330')
  .withName('My Controller')
  .withToken('cpsk_...')
  .withReconnect(true)
  .connect();

// Events
sf.onConnect(() => console.log('Connected'));
sf.onDisconnect((reason) => console.log('Disconnected', reason));
sf.onError((err) => console.error(err));
```

### Reading State

```javascript
// Get current value (async)
const opacity = await sf.get('/lumen/scene/0/layer/0/opacity');

// Subscribe to changes
sf.subscribe('/lumen/scene/*/layer/*/opacity', (value, address, meta) => {
  console.log(`${address} = ${value} (rev: ${meta?.revision})`);
});

// Subscribe with options
sf.subscribe('/controller/fader/*', callback, {
  maxRate: 30,
  epsilon: 0.01
});

// Unsubscribe
const unsub = sf.subscribe('/path', callback);
unsub();  // Stop listening
```

### Writing State

```javascript
// Set value
sf.set('/lumen/scene/0/layer/0/opacity', 0.5);

// Set with options
sf.set('/lumen/scene/0/layer/0/opacity', 0.5, {
  lock: true  // Request exclusive control
});

// Publish event
sf.emit('/lumen/cue/fire', { cue: 'intro' });

// Publish stream sample
sf.stream('/controller/fader/1', 0.75);
```

### Bundles (Atomic Operations)

```javascript
// Execute immediately
sf.bundle([
  { set: ['/light/1/intensity', 1.0] },
  { set: ['/light/2/intensity', 0.0] },
  { emit: ['/cue/fire', { id: 'intro' }] }
]);

// Schedule for future
sf.bundle([...], { at: sf.time() + 100000 }); // 100ms from now
```

### Discovery

```javascript
import { discover } from '@clasp-to/sdk';

// Ask a relay's rendezvous server (clasp-relay --rendezvous-port)
const routers = await discover({ rendezvousUrl: 'https://relay.example.com:7340', tag: 'lumen' });

// In browser, use known endpoints or QR scanning
```

The JavaScript clients do not query mDNS. The Rust crate `clasp-discovery` does mDNS and UDP broadcast discovery.

### Introspection

```javascript
// Signals the client has seen in ANNOUNCE and RESULT messages
const signals = sf.querySignals('/lumen/**');
// [{ address: '/lumen/scene/0/layer/0/opacity', type: 'param', ... }]
```

## 10.3 Python API

`clasp-to` 4.3.0, an asyncio client:

```python
import asyncio
from clasp import Clasp

async def main():
    # Connect
    sf = Clasp('wss://localhost:7330')
    await sf.connect()

    # Subscribe
    @sf.on('/lumen/scene/*/layer/*/opacity')
    def on_opacity(value, address):
        print(f'{address} = {value}')

    # Set
    await sf.set('/lumen/scene/0/layer/0/opacity', 0.5)

    await asyncio.Event().wait()  # keep running

asyncio.run(main())
```

Outside asyncio code, `sf.run()` connects and handles messages until the connection ends.

## 10.4 Embedded API

The design had a C API (`sf_init_udp`, `sf_set_f32`). It was not built. What exists is the Arduino library (C++, over raw TCP with any Arduino `Client` such as `WiFiClient`; it needs `clasp-router` built with its `tcp` feature, since `clasp-relay` has no TCP listener) and `clasp-embedded`, a `no_std` Rust crate without an allocator:

```cpp
#include <WiFi.h>
#include <Clasp.h>

WiFiClient tcp;
ClaspClient clasp(tcp);

void onFader(const char* address, ClaspValue value) {
  if (value.type == ClaspValue::Float) Serial.println(value.f);
}

void setup() {
  // ... join WiFi first
  clasp.connect("192.168.1.100", 7330, "ESP32");
  clasp.subscribe("/controller/fader/*", onFader);
}

void loop() {
  clasp.loop();  // Receive and dispatch; false when disconnected
  clasp.set("/sensors/light", (float)analogRead(34));
  delay(100);
}
```

---

# Part 11: Conformance Levels

## 11.1 Conformance Matrix

| Level | Requirements | Target |
|-------|--------------|--------|
| **Minimal** | WebSocket, HELLO/WELCOME, SET/PUBLISH | Browser apps |
| **Standard** | Minimal + SUBSCRIBE, Param/Event/Stream | Desktop apps |
| **Full** | Standard + Timeline, Gestures, Discovery, Bridges | Professional tools |
| **Embedded** | Raw TCP or another link, a subset of messages, fixed buffers | Microcontrollers |

## 11.2 Minimal Implementation (~200 LOC)

A minimal CLASP client needs:

1. WebSocket connection
2. The binary encoding (a router decodes MessagePack payloads too, but always answers in the binary encoding)
3. HELLO/WELCOME handshake
4. SET for sending params
5. SUBSCRIBE, and decoding SNAPSHOT, SET and PUBLISH for receiving

That's it. No discovery, no encryption, no complex state management.

## 11.3 Test Suite

`tools/clasp-test` in the repository checks a running server: connection,
parameters set and read back, events between two clients, round-trip
latency, a stress run and several clients at once.

```bash
cargo run -p clasp-test -- -u ws://localhost:7330 all
```

It is a smoke test, not a full conformance suite.

---

# Part 12: Comparison to Existing Protocols

## 12.1 Feature Matrix

| Feature | CLASP | OSC | MIDI 2.0 | Art-Net | MQTT | WebSocket |
|---------|------|-----|----------|---------|------|-----------|
| Browser native | Yes | No | No | No | Partial | Yes |
| Typed data | Yes | Partial | Yes | No | No | No |
| Semantic signals | Yes | No | Partial | No | No | No |
| State management | Yes | No | Partial | No | Partial | No |
| Conflict resolution | Yes | No | No | No | No | No |
| Time sync | Yes | Partial | Partial | No | No | No |
| Scheduled messages | Yes | Partial | No | No | No | No |
| Auto-discovery | Yes | No | Partial | Partial | No | No |
| Encryption built-in | Yes | No | No | No | Partial | Partial |
| Capability tokens | Yes | No | No | No | Partial | No |
| Introspection | Yes | No | Yes | Partial | No | No |
| Embedded friendly | Yes | Partial | Partial | Partial | Yes | No |
| P2P support | Yes | Partial | No | No | No | No |

## 12.2 Migration Paths

### From OSC
- Use OSC bridge
- Map addresses directly
- Gain: state management, discovery, types

### From MIDI
- Use MIDI bridge
- CC → Params, Notes → Events
- Gain: higher resolution, state, networking

### From WebSocket JSON
- Replace JSON with the CLASP binary encoding (the client libraries do this)
- Add signal type semantics
- Gain: efficiency, interoperability, discovery

### From MQTT
- Similar pub/sub model
- Add signal types
- Gain: locks and revisions, scheduled bundles, state for late joiners

---

# Part 13: Reference Implementations

## 13.1 Official Implementations

All in this repository:

| Name | Language | Version | Notes |
|------|----------|---------|-------|
| `@clasp-to/core` | JavaScript, TypeScript | 4.4.0 | Browser + Node.js 22 (`bindings/js/packages/clasp-core`) |
| `@clasp-to/sdk`, `@clasp-to/crypto` | JavaScript, TypeScript | 5.0.0 | Higher-level client and end-to-end encryption |
| `clasp-to` | Python | 4.3.0 | asyncio client (`bindings/python`) |
| `clasp-client`, `clasp-core` and the other `clasp-*` crates | Rust | 5.1.0 | Native; `clasp-wasm` builds a browser client |
| `clasp-embedded` | Rust (`no_std`) | 5.1.0 | No allocator, bring your own link |
| Arduino library | C++ | 1.2.0 | ESP32, ESP8266 and other boards, over raw TCP (`bindings/arduino`) |

## 13.2 Router Implementation

Two router programs are built on the `clasp-router` crate:

- **`clasp-relay`** (`deploy/relay`, also the Docker image `ghcr.io/lumencanvas/clasp-relay`): WebSocket (with `wss://` from `--ws-tls`), QUIC, MQTT and OSC servers, a rendezvous server for WAN discovery, auth with tokens and an app config, a journal with event replay, rules, federation, and clusters over NATS. Each feature is chosen when the relay is built and turned on with a flag.
- **`clasp-router`** (`tools/clasp-router`, package `clasp-router-server`): one transport per process (WebSocket by default; QUIC and TCP with the `quic` and `tcp` features), mDNS announcement, CPSK tokens, and a journal with the `journal` feature.

Apart from the relay's MQTT and OSC servers, bridges run outside the router: `clasp bridge` from the CLI, or the desktop Bridge app. There is no web admin UI.

```bash
docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay

cargo run --release -p clasp-router-server -- --listen 0.0.0.0:7330 --announce
```

---

# Appendix A: Wire Format Examples

Both examples are in the binary encoding, as `clasp_core::codec::encode` writes them.

## A.1 Simple SET Message

```
Hex: 53 41 00 1A 21 07 00 0E 2F 6C 75 6D 65 6E 2F 6F 70 61 63
     69 74 79 3F E8 00 00 00 00 00 00

Breakdown:
53          Magic ('S')
41          Flags (QoS confirm, no timestamp, encoding 1 = binary)
00 1A       Payload length (26 bytes)
[Binary payload]:
  21        SET
  07        Flags: no revision, no lock, value type f64
  00 0E     Address length (14)
  2F ... 79 "/lumen/opacity"
  3F E8 ... Value: 0.75 (f64)
```

## A.2 Bundle with Timestamp

```
Hex: 53 81 00 38 30 80 00 02 00 06 0D D7 10 22 A6 A0 00 14 21 07
     00 08 2F 6C 69 67 68 74 2F 31 3F F0 00 00 00 00 00 00 00 14
     21 07 00 08 2F 6C 69 67 68 74 2F 32 00 00 00 00 00 00 00 00

Breakdown:
53          Magic ('S')
81          Flags (QoS commit, no frame timestamp, encoding 1 = binary)
00 38       Payload length (56 bytes)
[Binary payload]:
  30        BUNDLE
  80        Flags: scheduled time present
  00 02     2 messages
  00 06 0D D7 10 22 A6 A0   Scheduled time (u64, µs since the Unix epoch)
  00 14     Length of the first message (20 bytes)
  21 07 00 08 "/light/1" 3F F0 ...   SET /light/1 1.0
  00 14     Length of the second message
  21 07 00 08 "/light/2" 00 00 ...   SET /light/2 0.0
```

---

# Appendix B: Security Considerations

## B.1 Threat Model

| Threat | Mitigation |
|--------|------------|
| Eavesdropping | TLS/DTLS encryption |
| MITM | Server certificate verification |
| Replay attacks | TLS, and tokens that expire; E2E key exchange tracks nonces |
| Unauthorized access | Tokens with scopes |
| DoS (rate flooding) | Per-session rate limits, session and queue limits |
| Parameter manipulation | Write scopes and relay app config write rules (tokens carry no range constraints) |

## B.2 Recommendations

1. **Always use WSS in production** (not WS)
2. **Check scopes** on every SET/PUBLISH (the router does)
3. **Rate limit** aggressively (60Hz is plenty for most params)
4. **Log security events** (failed auth, refused writes)
5. **Expire tokens** (max 24h, shorter for high-security)

---

# Appendix C: Glossary

| Term | Definition |
|------|------------|
| **Param** | A stateful value with revision tracking |
| **Event** | An ephemeral trigger with optional payload |
| **Stream** | High-rate continuous data |
| **Gesture** | Phased input (touch/pen/motion) |
| **Timeline** | Time-indexed automation |
| **Signal** | Any Param, Event, Stream, Gesture, or Timeline |
| **Node** | A CLASP client or server |
| **Router** | A CLASP server with routing capabilities |
| **Bridge** | A node that translates legacy protocols |
| **Session** | A connection with identity and state |
| **Bundle** | An atomic group of messages |

---

# Appendix D: Version History

| Version | Date | Changes |
|---------|------|---------|
| 1.0 | 2026-01 | Initial specification: Compact binary encoding, discovery, P2P, bridges, timing |

---

# Appendix E: Acknowledgments

CLASP builds on the shoulders of giants:
- OSC (Matt Wright, Adrian Freed)
- MIDI 2.0 (MMA, AMEI)
- WebRTC (W3C, IETF)
- mDNS/Bonjour (Apple, IETF)
- QUIC (Google, IETF)
- MessagePack (Sadayuki Furuhashi)

---

*CLASP: The universal language for creative tools.*
