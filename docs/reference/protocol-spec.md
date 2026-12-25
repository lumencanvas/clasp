---
title: Wire Protocol
description: CLASP binary protocol specification
order: 4
---

# Wire Protocol

CLASP uses a compact binary protocol over WebSocket (or QUIC/UDP/TCP). This page documents the frame format, message types, value encoding, and connection handshake.

The protocol supports two encoding versions: v0 (legacy MessagePack with named keys) and v1 (compact binary). The decoder auto-detects the format. All new implementations should use v1 binary encoding.

## Frame Format

Every CLASP message is wrapped in a frame:

```
Offset  Size   Field
0       1      Magic byte (0x53 = 'S')
1       1      Flags
2       2      Payload length (big-endian u16)
[4]     [8]    Timestamp (optional, u64 microseconds)
4/12    N      Payload (binary-encoded message)
```

**Flags byte layout:**

```
Bit 7-6:  QoS       (00=Fire, 01=Confirm, 10=Commit, 11=reserved)
Bit 5:    Timestamp present
Bit 4:    Encrypted
Bit 3:    Compressed
Bit 2-0:  Encoding version (0=MessagePack legacy, 1+=binary)
```

**Constants:**

| Name | Value | Description |
|------|-------|-------------|
| `MAGIC_BYTE` | `0x53` (`'S'`) | Frame start marker |
| `HEADER_SIZE` | `4` bytes | Header without timestamp |
| `HEADER_SIZE_WITH_TS` | `12` bytes | Header with timestamp |
| `MAX_PAYLOAD_SIZE` | `65535` bytes | Maximum payload (u16 max) |

## Message Types

20 message types organized by function:

| Code | Name | Direction | Default QoS | Description |
|------|------|-----------|-------------|-------------|
| `0x01` | Hello | C -> S | Fire | Connection initiation |
| `0x02` | Welcome | S -> C | Fire | Connection accepted |
| `0x03` | Announce | C -> S | Fire | Signal definitions a client offers ([Announce and Query](#announce-0x03-and-query-0x60)) |
| `0x04` | FederationSync | S <-> S | Confirm | Router-to-router federation sync |
| `0x10` | Subscribe | C -> S | Confirm | Subscribe to address pattern |
| `0x11` | Unsubscribe | C -> S | Confirm | Cancel subscription |
| `0x20` | Publish | C -> S, S -> C | varies | Event, stream, gesture, or timeline data |
| `0x21` | Set | C -> S, S -> C | Confirm | Set parameter value (stateful) |
| `0x22` | Get | C -> S | Fire | Request current value |
| `0x23` | Snapshot | S -> C | Fire | Bulk state delivery |
| `0x24` | Replay | C -> S | Confirm | Request journal replay |
| `0x25` | Logged | S -> C | Fire | Event with its log sequence, for a resumable subscription ([Event Replay](#event-replay)) |
| `0x30` | Bundle | C -> S | Commit | SETs and PUBLISHes checked together |
| `0x40` | Sync | C -> S, S -> C | Fire | Clock synchronization |
| `0x41` | Ping | bidirectional | Fire | Keepalive request |
| `0x42` | Pong | bidirectional | Fire | Keepalive response |
| `0x50` | Ack | S -> C | Fire | Acknowledgment |
| `0x51` | Error | S -> C | Fire | Error response |
| `0x60` | Query | C -> S | Fire | Signal introspection query |
| `0x61` | Result | S -> C | Fire | Query response |

Direction legend: C = Client, S = Server (Router).

## Value Types

| Code | Type | Encoding |
|------|------|----------|
| `0x00` | null | No data bytes |
| `0x01` | bool | 1 byte (0 = false, 1 = true) |
| `0x02` | i8 | 1 byte signed |
| `0x03` | i16 | 2 bytes big-endian signed |
| `0x04` | i32 | 4 bytes big-endian signed |
| `0x05` | i64 | 8 bytes big-endian signed |
| `0x06` | f32 | 4 bytes IEEE 754 |
| `0x07` | f64 | 8 bytes IEEE 754 |
| `0x08` | string | u16 length prefix + UTF-8 bytes |
| `0x09` | bytes | u16 length prefix + raw bytes |
| `0x0A` | array | u16 count + (type_code + value_data) per element |
| `0x0B` | map | u16 count + (string_key + type_code + value_data) per entry |

In the Rust SDK, `Value::Int(i64)` maps to type code `0x05` (i64) on encode. Decoding accepts any integer width (`0x02`-`0x05`) and widens to i64. Similarly, `Value::Float(f64)` maps to `0x07` (f64) but decoding accepts `0x06` (f32) and widens.

## QoS Levels

The QoS bits label a message. While a client is connected, its messages arrive in order for each sender. The router does not send a message again and does not remove duplicates, at any level. What a slow client loses depends on the signal type ([Backpressure](../deployment/scaling.md#backpressure-and-limits)). For events that must not be missed, use [Event Replay](../core/replay.md).

| Level | Code | Used for |
|-------|------|----------|
| Fire | `0` | Streams and gestures. Never acknowledged. |
| Confirm | `1` | SET, SUBSCRIBE and events. The router acknowledges a SET with an ACK, unless the client's Hello carried `noack`; it does not acknowledge a SUBSCRIBE (see [Connection Handshake](#connection-handshake)). |
| Commit | `2` | Bundles and timelines. Every entry of a bundle is checked before any applies, and the bundle is acknowledged like a SET. |

Default QoS by signal type:

| Signal Type | Default QoS |
|-------------|-------------|
| Param | Confirm |
| Event | Confirm |
| Stream | Fire |
| Gesture | Fire |
| Timeline | Commit |

## Signal Types

| Code | Type | Description |
|------|------|-------------|
| `0` | Param | Stateful parameter with revision tracking. Set via SET messages. |
| `1` | Event | Ephemeral trigger event. Sent via PUBLISH. |
| `2` | Stream | High-rate continuous data (e.g., audio samples). Sent via PUBLISH with samples array. |
| `3` | Gesture | Phased input (touch/pen/motion). Sent via PUBLISH with phase (Start/Move/End/Cancel) and gesture ID. |
| `4` | Timeline | Time-indexed automation with keyframes and easing. A PUBLISH whose value is a map: `{keyframes: [{time, value, easing, bezier?}], loop, start_time?, duration?}` (see [Timeline value](#timeline-value)). |

## Connection Handshake

```
Client                          Server
  |                                |
  |--- Hello (version, name,      |
  |    features, token) --------->|
  |                                |
  |<--- Welcome (version, session, |
  |     name, features, time) ----|
  |                                |
  |--- Subscribe (pattern) ------>|
  |<--- Snapshot (params[]) ------|
  |                                |
  |--- Subscribe (pattern) ------>|
  |<--- Snapshot (params[]) ------|
  |                                |
```

1. Client sends **Hello** with protocol version, client name, requested feature flags, and optional auth token.
2. Server responds with **Welcome** containing server version, assigned session ID, server name, supported features, and current server time (microseconds).
3. Client sends **Subscribe** messages for address patterns of interest.
4. For each subscription, the server sends a **Snapshot** containing the current state of the parameters it matches, if there are any.

A **Get** is answered with a **Snapshot** holding the one value. An address with no value (or one the app config hides from the client) gets no reply, so the client's GET times out, unless the client's Hello carried `notfound`: then the server sends **Error** 201 with the address, and the client fails that GET at once. The 5.0 Rust, JavaScript and Python clients set `notfound`; older clients and routers never see the bit or the reply.

The server also sends a Snapshot after Welcome and after each Subscribe, and either can arrive while a GET waits, holding a value older than one the client wrote just before asking. So a 5.0 server lists `getid` in Welcome, and a client that sees it gives each GET a correlation id (see [Get](#get-0x22)). The server returns that id on the GET's Snapshot and on an Error 201 or 301 in reply to it, and the client ends the GET only with the reply that carries its id. The id comes from the same counter as the client's subscription ids, so an Error's correlation id names one request. Without `getid` (a 4.5 server) a client sends no id and takes the next Snapshot entry for the address, as 4.5 clients do.

A SET or Bundle that succeeds is answered with an **Ack** holding the new revision, unless the client's Hello carried `noack`; a refused one gets an **Error** either way. The 5.0 Rust, JavaScript, Python, embedded and Arduino clients set `noack`, since none of them reads those ACKs.

The server does not acknowledge a plain SUBSCRIBE. A rejected subscription gets an **Error** (301 for missing read scope, 202 for an invalid pattern, 429 at the subscription limit). The only ACK for a subscription is the one that ends a resumable subscription's catch-up (see [Event Replay](#event-replay)).

If the Hello includes a token that fails validation, the server sends an **Error** message and closes the connection.

## Key Message Structures

### Hello (0x01)

```
[msg_type:u8=0x01]
[version:u8]
[feature_flags:u8]
[name:string]
[token:string]        (empty string = no token)
```

Feature flags bitmask: `param(0x80)`, `event(0x40)`, `stream(0x20)`, `gesture(0x10)`, `timeline(0x08)`, `federation(0x04)`, `noack(0x02)`: the client wants no ACK for a SET or Bundle that succeeds, `notfound(0x01)`: the client wants an Error 201 in reply to a GET of an address with no value (see [Connection Handshake](#connection-handshake)). A router that does not know a bit ignores it.

### Welcome (0x02)

```
[msg_type:u8=0x02]
[version:u8]
[feature_flags:u8]
[server_time:u64]     (microseconds since epoch)
[session:string]
[name:string]
[token:string]        (optional server-assigned token)
```

Feature flags: `param(0x80)`, `event(0x40)`, `stream(0x20)`, `gesture(0x10)`, `timeline(0x08)`, `resume(0x02)`: the router has an event log and accepts the SUBSCRIBE `resume` option, and `getid(0x01)`: the router returns a GET's correlation id on its reply. WELCOME does not carry the `federation(0x04)` bit.

### Set (0x21)

```
[msg_type:u8=0x21]
[flags:u8]
  bit 7:    has_revision
  bit 6:    lock
  bit 5:    unlock
  bit 4:    has_ttl
  bit 3-0:  value_type_code
[address:string]
[value_data:...]      (type-specific encoding, type from flags)
[revision:u64]        (if has_revision flag set)
[ttl:u32]             (if has_ttl flag set)
```

**TTL field encoding (u32):**

| Bits | Field | Description |
|------|-------|-------------|
| 31 | mode | `0` = sliding, `1` = absolute |
| 30-0 | seconds | TTL duration in seconds (max ~68 years) |

The router counts both modes from the param's last write; a GET or a snapshot does not extend either. A value of `0` means "never expires": the param is exempt from TTL eviction. When the `has_ttl` flag is clear (bit 4 = 0), the field is omitted and the param keeps the TTL an earlier SET gave it, or else the router's default (`--param-ttl`).

### Publish (0x20)

```
[msg_type:u8=0x20]
[flags:u8]
  bit 7-5:  signal_type (3 bits)
  bit 4:    has_timestamp
  bit 3:    has_id (gesture ID)
  bit 2-0:  gesture_phase (3 bits)
[address:string]
[value_indicator:u8]  (0=none, 1=value, 2=samples)
  if 1: [vtype:u8][value_data:...]
  if 2: [count:u16][f64 samples...]
[timestamp:u64]       (if has_timestamp)
[gesture_id:u32]      (if has_id)
[rate:u32]            (if remaining bytes)
```

#### Timeline value

A Timeline PUBLISH (signal type 4) carries its automation as the value (indicator 1), a map:

| Key | Type | |
|-----|------|-|
| `keyframes` | array of maps | In time order. Each has `time` (microseconds from the start), `value`, `easing` (`linear`, `ease-in`, `ease-out`, `ease-in-out`, `step` or `cubic-bezier`; `linear` when absent) and, for `cubic-bezier`, `bezier` (four numbers `x1, y1, x2, y2`). |
| `loop` | bool | Whether it repeats. `false` when absent. |
| `start_time` | int | Optional. When it starts, router clock, microseconds. |
| `duration` | int | Optional. Its length in microseconds, if not the last keyframe's time. |

Times may be sent as floats with no fraction (the JavaScript client sends every number as one). The router forwards a timeline as it is and does not store it; subscribers play it.

### Subscribe (0x10)

```
[msg_type:u8=0x10]
[id:u32]              (subscription ID)
[pattern:string]      (address pattern with wildcards)
[type_mask:u8]        (0xFF=all, bitmask: param=0x01, event=0x02, stream=0x04, gesture=0x08, timeline=0x10)
[opt_flags:u8]
  if bit 0: [max_rate:u32]
  if bit 1: [epsilon:f64]
  if bit 2: [history:u32]
  if bit 3: [window:u32]
  if bit 4: [resume:u64]  (always last; see Event Replay)
```

`max_rate` and `epsilon` thin the params and streams a subscriber gets; events, gestures and timelines are never thinned. They apply to each address separately.

- `max_rate` (updates per second): an update that comes sooner than `1/max_rate` after the last one sent for its address is held, a newer one replaces it, and the held one is sent when the interval ends. The subscriber always ends on the latest value. 0 means no limit.
- `epsilon`: a numeric value closer than `epsilon` to the last value sent for its address is not sent, and drops any held update. Values that are not numbers are always sent. 0 or less means no limit.

When several of a session's subscriptions match an address, the loosest limit applies, and a subscription without one lifts both. Routers before 5.0 ignore both options. `history` and `window` are carried on the wire, but a router does not use them.

### Bundle (0x30)

```
[msg_type:u8=0x30]
[flags:u8]
  bit 7: has_timestamp
[count:u16]           (number of inner messages)
[timestamp:u64]       (if has_timestamp)
[inner messages...]   (each: [length:u16][message_bytes...])
```

The timestamp is the router's clock in microseconds since the Unix epoch (the clock WELCOME reports). A bundle whose timestamp is in the future is checked when it arrives and refused at once if any entry may not be written; otherwise the router holds it and applies it at that time, checking it again then. A timestamp now or past applies at once. A session may have 256 bundles (about 1 MiB) waiting, at most an hour ahead; past that the bundle is refused with 429 or 101. Waiting bundles are dropped if the session ends or the router restarts. An ACK, for a client that wants one, comes when the bundle is applied.

### Get (0x22)

```
[msg_type:u8=0x22]
[address:string]
[flags:u8]            (optional: only with a correlation id)
  if bit 0: [correlation_id:u32]
```

A client sends the flags byte and id only to a server whose Welcome lists `getid`. Without them the message is byte for byte a 4.5 GET.

### Snapshot (0x23)

```
[msg_type:u8=0x23]
[count:u16]           (number of parameters)
[params...]           (each:)
  [address:string]
  [vtype:u8][value_data:...]
  [revision:u64]
  [opt_flags:u8]
    if bit 0: [writer:string]    (sent only to the session that wrote the value)
    if bit 1: [timestamp:u64]
[flags:u8]            (optional: only in reply to a GET that carried an id)
  if bit 0: [correlation_id:u32]
```

The trailing flags byte and id are present only on the reply to a GET that carried a correlation id, so a client that never sends one never sees them. Snapshots sent after Welcome and after a Subscribe never carry one.

### Error (0x51)

```
[msg_type:u8=0x51]
[code:u16]
[message:string]
[flags:u8]
  if bit 0: [address:string]
  if bit 1: [correlation_id:u32]
```

### Ack (0x50)

```
[msg_type:u8=0x50]
[flags:u8]
  if bit 0: [address:string]
  if bit 1: [revision:u64]
  if bit 2: [locked:u8]
  if bit 3: [holder:string]
  if bit 4: [correlation_id:u32]
```

An ACK that ends a resumable subscription's catch-up carries the subscription's pattern in `address`, the log position in `revision` and the subscription id in `correlation_id`.

### Logged (0x25)

```
[msg_type:u8=0x25]
[seq:u64]             (position in the router's event log)
[publish body]        (a PUBLISH without its 0x20 type byte)
```

### Announce (0x03) and Query (0x60)

A client sends ANNOUNCE to describe the signals it offers: for each one an address, a signal type and optional metadata (datatype, unit, range, default). The router keeps the definitions and acknowledges with an ACK whose address is the announcement's namespace. Announcing an address again replaces its definition. A definition is dropped once it has not been announced for the router's signal TTL (an hour by default on the relay, `--signal-ttl`).

QUERY asks for the definitions whose address matches a pattern; the router answers with RESULT.

When the router requires tokens:

- Each signal of an ANNOUNCE needs a `write` or `admin` scope that allows its signal type at its address, as a SET or PUBLISH of that signal would. If one is missing, the router answers ERROR 301 naming that address and registers none of the announcement.
- RESULT holds only definitions at addresses a `read` or `admin` scope of the token covers.

The router holds at most a fixed number of definitions (10,000 by default, 100,000 on the relay; no limit with `--no-ttl`). An ANNOUNCE that would add new addresses past that limit gets ERROR 429 and registers nothing; replacing definitions already held is always accepted.

### String Encoding

All strings in the binary protocol use a 2-byte big-endian length prefix followed by UTF-8 bytes:

```
[length:u16][utf8_bytes:length]
```

Maximum string length: 65535 bytes.

### Address Limits

An address or pattern in a message sent to a router starts with `/` (see [Addresses without the leading slash](#addresses-without-the-leading-slash)) and should have no empty segment except a trailing one. A router takes `/a//b` as 4.5 did, but it is deprecated: a cluster cannot carry it between pods, so it reaches only clients of the pod it was written to. An address may be at most 1024 bytes long, have at most 64 segments and, for a pattern, contain `**` at most 8 times (counting `**` inside a segment). The router refuses a message over a limit with ERROR 200 and keeps the connection; inside a BUNDLE, one address over a limit refuses the whole bundle. MQTT topics and OSC addresses are held to the same limits after the namespace is added; a namespace configured without its leading `/` (`osc`) gets one. Messages a router sends are not checked, so a client still receives a SNAPSHOT holding an address stored before the limits existed.

### Addresses without the leading slash

Deprecated, for apps written against 4.x routers. A router adds the leading `/` to the address or pattern of a SET, GET, PUBLISH, SUBSCRIBE, QUERY or REPLAY, and of each of these in a BUNDLE, when it lacks one, before the limits above apply; `a/b` is `/a/b` in the router's store, scopes and subscriptions. From the first such message on, the router sends that session each address without the slash where only its subscriptions or GETs sent without the slash match it, unchanged where only its slashed subscriptions match or none does, and in both spellings (the one without the slash first; in a SNAPSHOT or BUNDLE, both entries) where both kinds match. This covers SET, PUBLISH, LOGGED, SNAPSHOT, BUNDLE, and the address of an ERROR or ACK. ANNOUNCE and FEDERATION_SYNC keep the strict rule, and an empty address is refused.

## Error Codes

The server sends ERROR messages (type `0x51`) with a numeric error code, a human-readable message, and optionally the address that caused the error. Error codes are organized into five ranges:

### Protocol Errors (100-199)

| Code | Name | Description |
|------|------|-------------|
| 100 | `InvalidFrame` | Defined for a malformed frame header. The router does not send it. |
| 101 | `InvalidMessage` | A second HELLO on a connection, or a BUNDLE scheduled more than an hour ahead of the router's clock |
| 102 | `UnsupportedVersion` | Defined for a protocol version the server does not support. The router does not send it. |

A frame the router cannot decode (bad magic byte, unknown type code, corrupt encoding) gets no ERROR: the router logs it and drops it. Before HELLO, it closes the connection.

### Address Errors (200-299)

| Code | Name | Description |
|------|------|-------------|
| 200 | `InvalidAddress` | Address string does not conform to CLASP path rules (empty), or exceeds the [address limits](#address-limits) |
| 201 | `AddressNotFound` | Reply to a GET of an address with no value, sent only to a client whose Hello carried `notfound`. The error's address is the GET's. |
| 202 | `PatternError` | Subscription pattern contains invalid wildcard syntax |

### Auth Errors (300-399)

| Code | Name | Description |
|------|------|-------------|
| 300 | `Unauthorized` | The router requires a token and got none, or one it does not accept (unknown, revoked or malformed) |
| 301 | `Forbidden` | Token is valid but lacks the required scope for the requested action, or its scopes changed since the session began (the session is closed) |
| 302 | `TokenExpired` | Token signature is valid but the token has passed its expiration time |
| 403 | (none) | A write rule (app config) refused the write, or, for a federation peer, the address is outside the namespaces it declared. A BUNDLE with any entry the session may not write (scope, rule or namespace) is refused whole with 403, before any entry is applied. |

### State Errors (400-499)

| Code | Name | Description |
|------|------|-------------|
| 400 | `RevisionConflict` | SET included an expected revision that does not match the current revision on the server. Also sent when the store refuses a SET for another reason (the store is full, a conflict strategy refused it); read the message. |
| 401 | `LockHeld` | SET attempted to write to a locked address and the lock is held by a different session |
| 402 | `InvalidValue` | Defined for a value that fails validation. The router does not send it: a write an app config rule refuses gets 403. |
| 404 | (none) | A P2P signal's target session is not connected to this router (in a cluster, to any pod). |
| 410 | (none) | A resumable SUBSCRIBE asked for events after a cursor older than the event log still holds. The replay follows. |
| 429 | (none) | Too many: messages over the rate limit, subscriptions over the limit, a new pattern past a cluster pod's `--max-bus-subjects`, an ANNOUNCE past the signal registry's limit, or scheduled bundles over what a session may have waiting (256, about 1 MiB). |

### Server Errors (500-599)

| Code | Name | Description |
|------|------|-------------|
| 500 | `InternalError` | Unexpected server error: a router with tokens but no validator, or a journal query that failed |
| 501 | `ServiceUnavailable` | The router cannot do this now: a REPLAY on a router without a journal, a `--strict-params` write while NATS does not answer, a P2P signal whose target's pod cannot be reached, or the close of a session another pod now holds |
| 502 | `Timeout` | The session was idle for the session timeout and did not answer a ping; the router closes it |
| 503 | (none) | Sent in several cases; read the message. At HELLO, a token the router cannot check right now (the client should retry). A notice that messages to this client are being dropped because its outbound queue is full ("Buffer overflow", the connection stays open). The reason sent before the router disconnects a client that keeps falling behind on Events ("too many events dropped"). With an event log: the router closes the connection of a resumable subscriber that fell behind or whose replay could not be read ("Reconnect to resume"), a publisher in a cluster gets it when a logged event could not be stored, and an operator closing a session from the console or another admin tool sends it with the reason. |

### Handling Errors

Clients receive errors as ERROR messages on the connection. The JavaScript client logs an ERROR from the router and keeps it for `getLastError()`; `onError` gets connection failures, a refused token and exceptions thrown in subscription callbacks. The Python client passes each router ERROR to `on_error` as a `RouterError`.

```javascript
client.onError((err) => {
  console.error('CLASP error:', err);
});

// Check the last ERROR the router sent
const lastErr = client.getLastError();
if (lastErr) {
  console.log(`Code ${lastErr.code}: ${lastErr.message}`);
}
```

**Recommended handling by category:**

- **100s (Protocol)**: These indicate a client bug or version mismatch. Log and fix the client code.
- **200s (Address)**: Check your address strings and patterns for typos or invalid characters.
- **300s (Auth)**: Re-authenticate, refresh the token, or request additional scopes.
- **400s (State)**: Re-read the current value and retry (for conflicts), or wait for the lock to release.
- **500s (Server)**: Retry with backoff. If persistent, check server logs.

## Event Replay

A router with an event log (relay `--replay-pattern`) numbers the Events published to logged addresses and keeps them for a while. See [Event Replay](../core/replay.md) for the behavior; this is the wire side.

1. The router lists `resume` in WELCOME features.
2. The client sends SUBSCRIBE with `resume` set: `0` for everything the log holds, the largest u64 (`0xFFFFFFFFFFFFFFFF`) to start from now, or the last sequence it saw.
3. If the cursor is older than the log, the router sends ERROR 410 (address = pattern, correlation_id = subscription id).
4. The router sends the logged events after the cursor that match the pattern and the new connection may read, as LOGGED, in sequence order, then an ACK with the log position (see Ack). Live events that arrive during the replay are held and sent after it, in order.
5. From then on, logged events for the subscription arrive as LOGGED. Delivery is per session, not per subscription: when any resumable subscription of the session matches a logged event, the session gets one LOGGED frame, and that frame also stands for the event on the session's plain subscriptions to the same address. A client must hand LOGGED to every matching subscription. A session with no matching resumable subscription gets the event as PUBLISH, as do events that are not logged.

The client keeps the highest sequence per subscription (from LOGGED and from the ACK), drops LOGGED at or below it, and sends it as `resume` when it subscribes again.

Compatibility: an older client never sets `resume` and so never receives LOGGED. An older router ignores the unknown option bit and the bytes after the known options, and an older decoder ignores the WELCOME `0x02` bit. `resume` is written after every other option so the older options keep their offsets.

## Backward Compatibility

The decoder auto-detects v0 (MessagePack) vs v1 (binary) encoding by inspecting the first byte of the payload:

- If the byte matches a MessagePack map marker (`0x80`-`0x8F`, `0xDE`, `0xDF`), the payload is decoded as legacy MessagePack.
- Otherwise, the byte is treated as a message type code and decoded as binary.

The frame flags `version` field (bits 0-2) also indicates the encoding: 0 for MessagePack, 1 for binary.

## Next Steps

- [CLASP CLI Reference](clasp-cli.md): use the CLI to test protocol interactions
- [Architecture](../concepts/architecture.md): understand how messages flow through the system
- [App Config Schema](app-config-schema.md): configure write validation and snapshot filtering
