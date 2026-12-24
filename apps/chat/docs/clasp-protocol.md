# CLASP Protocol

CLASP (Creative Low-Latency Application Streaming Protocol) is a real-time state synchronization protocol. This document covers how the chat app uses CLASP and the protocol's internals.

## Protocol Overview

CLASP provides three communication primitives over a single WebSocket connection:

| Operation | Method | Persistence | Pattern Matching | Use Case |
|-----------|--------|-------------|-----------------|----------|
| **set** | `client.set(address, value)` | Persistent (param) | Wildcard subscribers notified | Room metadata, presence, typing, profiles, bans |
| **emit** | `client.emit(address, payload)` | Ephemeral (event) | Wildcard subscribers notified | Chat messages, edit/delete, key exchange events |
| **subscribe** | `client.on(pattern, callback)` | N/A | `*` and `**` globs | Listen for changes on address patterns |

Additional operations:

| Operation | Method | Description |
|-----------|--------|-------------|
| **get** | `client.get(address)` | One-shot read of current param value |
| **stream** | `client.stream(address, value)` | High-frequency ephemeral updates (best effort, no confirmation) |
| **bundle** | `client.bundle(messages, opts)` | Batch multiple operations in a single frame |

### set vs emit

- **`set(address, value)`**: Stores `value` at `address` in the relay's state. All subscribers matching that address are notified. Setting `value` to `null` stores `null`, which the app treats as removed. The value persists across sessions and is included in state snapshots.

- **`emit(address, payload)`**: Sends `payload` to all subscribers matching `address`. Nothing is stored. If no one is subscribed, the event is lost. Used for messages because they are persisted client-side in IndexedDB, not on the relay.

### Subscription Patterns

CLASP subscriptions use glob-style pattern matching:

| Pattern | Matches |
|---------|---------|
| `/chat/room/abc/messages` | Exact address only |
| `/chat/room/abc/presence/*` | Any single segment: `/chat/room/abc/presence/user-1`, etc. |
| `/chat/room/*/meta` | Any room's meta: `/chat/room/abc/meta`, `/chat/room/xyz/meta` |
| `/chat/registry/**` | All addresses under `/chat/registry/` at any depth (not `/chat/registry` itself) |

The callback receives `(value, address, meta)`:
- `value`: The data (for `set`: the new value or `null` on delete; for `emit`: the event payload)
- `address`: The exact address that triggered the callback
- `meta`: For a param, its `revision` and `timestamp` (from a snapshot, or a live SET from a 5.0 relay); not given for an event

## Connection Lifecycle

```
Client                                      Relay
  │                                           │
  │──── WebSocket connect ───────────────────>│
  │                                           │
  │──── HELLO { name, token, features } ─────>│
  │                                           │  Token validation
  │                                           │  Scope extraction
  │<──── WELCOME { session, name, time } ─────│
  │                                           │
  │<──── SNAPSHOT { params } ─────────────────│  Params the token may read
  │                                           │
  │──── SUBSCRIBE { pattern } ───────────────>│  Read scope check
  │<──── SNAPSHOT { params } ─────────────────│  Current values it matches
  │──── SET { address, value } ──────────────>│  Scope + write rule check
  │──── PUBLISH { address, payload } ────────>│  Scope + write rule check
  │                                           │
  │<──── SET { address, value } ──────────────│  Subscription match
  │<──── PUBLISH { address, payload } ────────│  Subscription match
  │                                           │
  │  ... bidirectional real-time exchange ...  │
```

### HELLO Handshake

The client initiates with a HELLO message containing:
- `version`: Protocol version
- `name`: Display name
- `token`: CPSK auth token (from `/auth/register`, `/auth/login`, or `/auth/guest`)
- `features`: Requested protocol features (`['param', 'event', 'stream', 'gesture', 'timeline']`)

The relay validates the token against the CpskValidator, extracts scopes, and responds with WELCOME containing the session ID, the relay's name and features, and its time. It checks the token again every 15 seconds (`--token-recheck`) and closes the session when the token expires or is revoked.

### SNAPSHOT

After WELCOME, the relay sends a SNAPSHOT containing all current param values that the client is authorized to read and that the app config's visibility rules let it see. This populates the client-side cache so that subsequent subscriptions fire immediately for existing state.

## Binary Codec

CLASP uses a compact binary frame format over WebSocket binary frames:

```
┌──────────┬──────────┬──────────────┬─────────────────────┬──────────┐
│ Magic(1B)│ Flags(1B)│ Length(2B)   │ Timestamp(8B, opt.) │ Payload  │
└──────────┴──────────┴──────────────┴─────────────────────┴──────────┘
```

- **Magic**: `0x53` (`S`)
- **Flags**: QoS (bits 7 and 6), timestamp present (bit 5), encrypted (bit 4), compressed (bit 3), encoding version (bits 2 to 0: 1 is the compact binary encoding clients send, 0 is MessagePack)
- **Length**: Payload size, big-endian `uint16` (at most 65535)
- **Timestamp**: Microseconds, present when its flag is set
- **Payload**: The message, starting with its type code

The binary codec is implemented in the `@clasp-to/core` npm package (client) and the `clasp-core` Rust crate (server). The full format is in the [protocol specification](../../../docs/reference/protocol-spec.md).

## Message Types

| Code | Name | Direction | Description |
|------|------|-----------|-------------|
| 0x01 | HELLO | C -> S | Connection init with auth token |
| 0x02 | WELCOME | S -> C | Connection accepted, session ID |
| 0x03 | ANNOUNCE | C -> S | Declare signals (not used by the chat app) |
| 0x10 | SUBSCRIBE | C -> S | Register pattern subscription |
| 0x11 | UNSUBSCRIBE | C -> S | Remove subscription |
| 0x20 | PUBLISH | C <-> S | Event, stream sample, gesture or timeline; the relay forwards it to subscribers |
| 0x21 | SET | C <-> S | Write a param; the relay forwards it to subscribers |
| 0x22 | GET | C -> S | One-shot param read |
| 0x23 | SNAPSHOT | S -> C | Param values: after WELCOME, after SUBSCRIBE, and in reply to GET |
| 0x24 | REPLAY | C -> S | Ask for journaled history (not used by the chat app) |
| 0x25 | LOGGED | S -> C | An event from the relay's event log, for a resumable subscription (not used by the chat app) |
| 0x30 | BUNDLE | C -> S | Batched operations |
| 0x40 | SYNC | C <-> S | Clock synchronization |
| 0x41 | PING | C <-> S | Keepalive |
| 0x42 | PONG | C <-> S | Keepalive reply |
| 0x50 | ACK | S -> C | Confirms a write that asked for it |
| 0x51 | ERROR | S -> C | Error response |
| 0x60 | QUERY | C -> S | Ask for signal definitions |
| 0x61 | RESULT | S -> C | Response to QUERY |

## Address Space

The chat app uses a structured address space under `/chat/`:

### User Addresses

```
/chat/user/{userId}/profile              User profile (name, avatarColor, status)
/chat/user/{userId}/signingKey           ECDSA public key for message verification
/chat/user/{userId}/friends/{friendId}   Friend record (name, avatarColor, addedAt)
/chat/user/{userId}/dms/{roomId}         DM inbox notification
```

### Room Addresses

```
/chat/room/{roomId}/meta                            Room metadata (name, type, encrypted, creatorId, passwordSalt, passwordCheck, namespace)
/chat/room/{roomId}/messages                        Message events (emit only, not persisted on relay)
/chat/room/{roomId}/presence/{uid}                  User presence (set with heartbeat, null on leave)
/chat/room/{roomId}/typing/{uid}                    Typing indicators (set true/null)
/chat/room/{roomId}/admin/{uid}                     Admin role records
/chat/room/{roomId}/bans/{uid}                      Ban records
/chat/room/{roomId}/kicks/{uid}                     Kick records ({by, timestamp})
/chat/room/{roomId}/reactions/{msgId}/{emoji}        Reaction record ({users: []})
/chat/room/{roomId}/video/presence/{sessionId}       Video presence heartbeat
/chat/room/{roomId}/video/signal/{sessionId}         WebRTC signaling (offer/answer/ICE) for that session
```

### E2E Addresses

Written by `@clasp-to/crypto` (wire v2); see [security.md](security.md#e2e-encryption).

```
/chat/room/{roomId}/_e2e/pubkey/{userId}     Signed announcement: identity and ECDH keys, password proof
/chat/room/{roomId}/_e2e/keyex/{peerId}      Room key sealed for one member (emit)
```

### Registry Addresses

```
/chat/registry/rooms/{roomId}                Public room listing
/chat/registry/ns/{namespace}/{roomId}       Room in namespace
/chat/registry/ns-meta/{namespace}           Namespace metadata
/chat/registry/ns-meta/{namespace}/__auth    Cleared by the app; the relay hides it from every client
```

### Friend Addresses

```
/chat/requests/{targetId}/{fromId}           Friend request (two-step handshake)
```

## Scope Enforcement

Every CLASP operation is checked against the token's scope list before execution. Scopes follow the format `action:pattern` where:

- `action` is `read` or `write` (the actions the chat app's scopes use; `admin` and `federation` also exist)
- `pattern` is a glob path (supports `*` for single segment, `**` for recursive)

A `set()` or `emit()` requires a `write` scope matching the target address. A `subscribe()` requires a `read` scope that covers the whole pattern, and a `get()` a `read` scope matching the address. The relay also checks read scopes on every frame it sends a session, and applies the app config's write rules (creator and admin checks, bans, friendship for DMs) after the scope check.

### Current Scope Set (per user)

From `deploy/relay/config/chat.json` (`{userId}` is the token's user):

```
read:/chat/user/{userId}/**
read:/chat/user/*/profile
read:/chat/user/*/signingKey
read:/chat/room/**
read:/chat/registry/**
read:/chat/requests/{userId}/**
write:/chat/user/{userId}/**
write:/chat/requests/**
write:/chat/user/*/dms/*
write:/chat/room/*/messages
write:/chat/room/*/presence/{userId}
write:/chat/room/*/typing/{userId}
write:/chat/room/*/reactions/**
write:/chat/room/*/video/**
write:/chat/room/*/_e2e/pubkey/{userId}
write:/chat/room/*/_e2e/keyex/*
write:/chat/room/*/admin/*
write:/chat/room/*/bans/*
write:/chat/room/*/kicks/*
write:/chat/room/*/meta
write:/chat/registry/rooms/*
write:/chat/registry/ns/**
write:/chat/registry/ns-meta/**
```

Key security restrictions:
- E2E announcements are restricted to the user's own userId (and signed by the user's identity key)
- Presence and typing paths are userId-scoped, preventing impersonation
- All profile paths are userId-scoped

## Client SDK Usage

The `@clasp-to/core` package is used via `ClaspBuilder`:

```javascript
const builder = new ClaspBuilder('wss://relay.clasp.chat')
  .name('Alice')
  .token(cpskToken)
  .features(['param', 'event', 'stream', 'gesture', 'timeline'])
  .reconnect(true)

const client = await builder.connect()

// Persistent state
client.set('/chat/room/abc/presence/user-1', { name: 'Alice', ... })

// Ephemeral event
client.emit('/chat/room/abc/messages', { text: 'Hello', ... })

// Subscribe with glob
const unsub = client.on('/chat/room/abc/presence/*', (value, address) => {
  // value: the data, address: exact path that changed
})

// One-shot read
const meta = await client.get('/chat/room/abc/meta')

// Cleanup
unsub()
client.close()
```

## Rate Limiting

| Layer | Limit | Scope |
|-------|-------|-------|
| Client JS | 5 messages/sec | Per room view (`useChat` instance) |
| CLASP relay | 1000 operations/sec, bursts of 2000 (`--rate-limit` and `--rate-burst` defaults) | Per client |
| Auth login | 5 failed attempts/60 s, then 429 | Per IP |
| Auth login | From 5 failures/60 s, each login waits 250 ms, doubling with each further failure up to 8 s | Per username |
| Auth register/guest | 10 attempts/60 s | Per IP |
