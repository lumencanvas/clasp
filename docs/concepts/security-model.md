---
title: Security Model
description: Threat model, token types, and scope enforcement in CLASP
order: 3
---

# Security Model

CLASP's security model covers four layers: encryption (TLS on the transport), authentication (four token types that identify who is connecting), authorization (scoped permissions that control what each session can do), and data isolation (app config rules that control what each session can see).

These layers are independent and additive. You can run with none of them during development, enable TLS for a trusted LAN, or stack all four for a multi-tenant production deployment.

## Security Modes

CLASP supports three security modes, chosen at deployment time:

| Mode | Encryption | Auth | Use Case |
|---|---|---|---|
| Open | None | None | Local development, trusted isolated network |
| Encrypted | TLS | None | Trusted network where data must be protected in transit |
| Authenticated | TLS | Tokens | Production, multi-user, untrusted network |

Open mode is the default. The relay starts with no TLS and no auth unless you pass the relevant flags. This is intentional: security should be easy to add, but it should not block getting started.

In authenticated mode, every connecting client must present a valid token. The router rejects connections without tokens and enforces scoped permissions on every operation for the lifetime of the session.

## Token Types

CLASP supports four token types, each designed for a different scenario. They can all be active at the same time: the router dispatches to the correct validator based on the token prefix. Every type needs the relay's `--auth-port`; without it the relay runs in open mode.

### CPSK Tokens (`cpsk_`)

Pre-shared key authentication. The simplest token type, designed for user-facing applications.

**Flow:**
1. Client sends username and password to the auth HTTP endpoint (`POST /auth/register` or `POST /auth/login`).
2. Server hashes the password with Argon2id, stores the account in the auth database, and returns a `cpsk_` token. Its scopes come from the app config scope templates, with `{userId}` set to the user's id; clients cannot choose them.
3. Client connects to the router WebSocket with the token in the Hello message.
4. Router looks the token up in the relay's in-memory token store and creates a session with the token's scopes.

Guest tokens (`POST /auth/guest`) skip the password step. They get the same scope templates as registered users, with `{userId}` set to the guest's id, so the templates decide what a guest can reach. A relay with `--auth-port` and no `--app-config` still starts, as 4.5 did, but gives every guest, registered user and login `read:/**` and `write:/**`, and logs a warning (deprecated). Pass `--app-config`, or turn both endpoints off with `--no-guest` and `--no-register`. A token issued without scope templates (a login, with both off) grants nothing.

CPSK tokens live in the memory of the relay that issued them: they are lost when it restarts, and other relays in a cluster do not know them.

**Best for:** Web apps, mobile apps, any scenario where users log in with credentials.

### Signed Tokens (`rtk_`)

When the relay is started with `--token-signing-key` (built with the `caps` feature), the same register, login and guest endpoints issue `rtk_` tokens instead of CPSK tokens. A signed token carries the user id, the scopes and the expiry, signed with Ed25519. Every relay started with the same key accepts it without a shared store, so a client can log in on one pod of a cluster and connect to another. A signed token cannot be revoked; it is valid until it expires. See [Signed tokens for a cluster](../auth/cpsk.md#signed-tokens-for-a-cluster).

**Best for:** Register and login flows on a cluster of relays.

### Capability Tokens (`cap_`)

Ed25519-signed tokens following the UCAN (User Controlled Authorization Networks) model. These tokens are self-contained: the router verifies them cryptographically without a database lookup.

**Flow:**
1. The relay is given the trust anchor's public key (`--trust-anchor`).
2. The trust anchor signs a token. Without an audience it is a bearer token, presented as is. With an audience it is a grant to that key.
3. The holder of a granted key delegates narrower tokens from the grant by signing them with that key; each embeds its parent in the chain.
4. The router verifies every signature in the chain back to the trust anchor, checks that each link was granted to the key that signed the next, and refuses a grant presented on its own.

**Delegation rules:**
- Scopes can only be narrowed, never broadened. A token with `write:/lighting/**` can delegate `write:/lighting/zone-1/**` but not `write:/audio/**`. A token with any scope its parent does not cover is rejected as a whole; the router does not quietly narrow it.
- Expiration is clamped: a token expires at the earliest expiry in its chain.
- Actions are not widened: `admin` delegates anything, `write` only `write`, `read` only `read`, `federation` only `federation`. A write scope limited to signal types delegates only a subset of them.
- The subject set by the root token is kept unchanged through the chain.
- Maximum delegation depth is enforced to prevent unbounded chains.

**Best for:** IoT devices, third-party integrations, offline token issuance, scenarios where the token issuer and the router are not always connected.

### Entity Tokens (`ent_`)

Registry-backed persistent identity tokens for devices and services. Unlike CPSK tokens (tied to user credentials) and capability tokens (tied to delegation chains), entity tokens represent long-lived identities managed through a REST API.

**Flow:**
1. The entity registry is enabled on the relay (`--registry-db`, with `--auth-port`).
2. An admin registers the device's public key via the registry REST API.
3. The device mints an `ent_` token with its private key (`clasp token entity mint --key device.key`) and connects with it.
4. The router checks the token's signature against the registered key and checks the entity's status (Active, Inactive, or Revoked).

**Lifecycle:** Entities can be deactivated (temporarily denied access) or revoked (permanently denied access) through the registry API without rotating tokens or restarting the router.

**Best for:** Permanent installations, device fleets, services that need stable identity across restarts and network changes.

## ValidatorChain

The router uses a ValidatorChain to dispatch tokens to the correct validator. All four validators can be active at the same time. Dispatch is based on the token prefix:

```
Token arrives with Hello message
  │
  ├─ prefix "cpsk_" ──> CpskValidator
  │                       └─ Lookup in the in-memory token store
  │                       └─ Return the scopes stored with the token
  │
  ├─ prefix "rtk_"  ──> SignedTokenValidator
  │                       └─ Verify the Ed25519 signature
  │                       └─ Check expiration
  │                       └─ Return the scopes in the token
  │
  ├─ prefix "cap_"  ──> CapabilityValidator
  │                       └─ Decode token chain
  │                       └─ Verify each Ed25519 signature
  │                       └─ Check expiration at each level
  │                       └─ Check each token's scopes are covered by its parent's
  │                       └─ Return the presented token's own scopes
  │
  ├─ prefix "ent_"  ──> EntityValidator
  │                       └─ Lookup in registry database
  │                       └─ Check entity status (Active?)
  │                       └─ Return scopes from registry entry
  │
  └─ unknown prefix ──> Reject connection
```

If no validators are configured (open mode), the router accepts all connections with unrestricted scopes.

## Scope Format

Every token carries a list of scopes that define what the session is allowed to do. Scopes use the format `action:pattern`.

### Actions

| Action | Allows |
|---|---|
| `read` | `subscribe`, `get`, receive snapshots |
| `write` | `set` and `publish` on the same pattern |
| `admin` | Everything `read` and `write` allow, subscriptions included, plus the registry and journal REST APIs and acting as a federation peer |
| `federation` | Acting as a federation peer for namespaces inside the pattern, nothing else; see [Federation](../server/federation.md#authentication) |

A `write` scope does not allow reading: no SUBSCRIBE, no GET, no values in snapshots. Declare a `read` scope as well for paths a client should both write and read; leave it out for write-only paths such as another user's inbox.

A `write` scope can be limited to signal types: `write[param]:/mixer/**` allows SET only, `write[event|stream]:/input/**` allows PUBLISH of events and streams only. See [Signal Types in Scopes](../auth/README.md#signal-types-in-scopes).

### Patterns

Patterns use path-style matching:

| Pattern | Matches |
|---|---|
| `/lighting/zone-1/brightness` | Exactly that address |
| `/lighting/zone-1/*` | Any single segment under `/lighting/zone-1/` |
| `/lighting/**` | Any address starting with `/lighting/`, at any depth |
| `/**` | Everything (used for admin tokens) |

### Examples

| Scope | Effect |
|---|---|
| `read:/lighting/**` | Can subscribe to and get any lighting data. Cannot write. |
| `write:/lighting/zone-1/*` | Can write any param directly under zone-1, but not read it. Cannot access zone-2. |
| `write[param]:/mixer/**` | Can SET params under `/mixer/`, but not publish events or streams there. |
| `write:/chat/room/*/messages` | Can post messages to any chat room. Cannot modify room settings. |
| `admin:/**` | Can read, subscribe to and write everything. A CPSK token with this scope can also use the registry and journal REST APIs. |
| `read:/**`, `write:/sensors/my-device/**` | Can read everything, but can only write to own sensor namespace. |

### Enforcement

Scopes are checked on every operation, not just at connection time. If a client with `read:/lighting/**` sends a SET message to `/lighting/zone-1/brightness`, the router rejects the operation with an authorization error. The state is not modified, no subscribers are notified, and the client receives an error response.

The snapshot a client receives right after WELCOME holds only the params a `read` or `admin` scope of its token covers, by the same rule as `subscribe`. A `write` scope alone does not put a param in it.

A subscription pattern must fall entirely inside one `read` or `admin` scope. `read:/lighting/*` allows subscribing to `/lighting/*` or `/lighting/zone-1`, but not to `/lighting/**`, which reaches deeper levels; the router refuses that with ERROR 301. The same rule applies to REPLAY, MQTT topic filters and federation namespaces. A pattern with `?`, `[...]` or `{...}` is allowed only by the identical scope or by a scope over `/**`.

## Session Lifecycle

```
Client                              Router
  │                                    │
  │  1. Connect (transport handshake)  │
  │ ──────────────────────────────────>│
  │                                    │
  │  2. Hello (token, client_name)     │
  │ ──────────────────────────────────>│
  │                                    │  3. Validate token
  │                                    │     (ValidatorChain)
  │                                    │  4. Create session:
  │                                    │     - session_id
  │                                    │     - client_name
  │                                    │     - scopes
  │                                    │     - connected_at
  │                                    │     - subscriptions: []
  │  5. Welcome (session_id, config)   │
  │ <──────────────────────────────────│
  │                                    │
  │  6. Subscribe / Set / Get / ...    │
  │ ──────────────────────────────────>│  7. Check scopes
  │                                    │     for EVERY operation
  │  ...                               │
  │                                    │
  │  8. Disconnect                     │
  │ ──────────────────────────────────>│  9. Clean up session:
  │                                    │     - Remove subscriptions
  │                                    │     - Release locks
  │                                    │     - Notify presence
```

The session is the unit of authorization. Every subscription and every write operation is checked against the session's scopes, which are fixed when the session starts. The router also checks the token after the connection is open:

- Every token type with an expiry closes its session with ERROR 302 the moment it expires. CPSK and signed tokens expire after `--token-ttl`; a capability token at the earliest expiry in its chain.
- Every `--token-recheck` seconds (default 15) the router validates each session's token again. A token that now grants different scopes closes the session with ERROR 301. A token that is revoked or unknown, such as a deleted CPSK token or an entity that was deactivated or revoked, closes it with ERROR 300 when two checks in a row say so.
- Capability and signed tokens cannot be revoked. They stay valid until they expire.

See [CPSK Tokens](../auth/cpsk.md#enable) for the recheck details.

## Capability Delegation

Capability tokens form a chain of trust from a root authority down to the final holder. Each link in the chain narrows the permissions. Only a grant (a token with an audience) can be delegated, and only by the holder of the audience key; the token a device presents is a bearer token with no audience:

```
Trust Anchor (configured on relay)
  │
  │  Signs root token
  │  Scopes: admin:/**
  │  Expires: 2027-01-01
  │
  v
Root Grant (audience: the system admin's key)
  │
  │  Admin signs a delegated grant with that key
  │  Scopes: write:/lighting/**     <-- narrowed from admin:/**
  │  Expires: 2026-06-01            <-- clamped from 2027-01-01
  │
  v
Delegated Grant (audience: the lighting operator's key)
  │
  │  Operator signs a bearer token with that key
  │  Scopes: write:/lighting/zone-1/**   <-- narrowed again
  │  Expires: 2026-03-01                 <-- clamped again
  │
  v
Device Token (bearer, no audience; held by lighting fixture)
```

The router verifies this chain by:

1. Checking the final signature against the delegating key, and that the presented token has no audience.
2. Walking up the chain, verifying each signature and that each link was granted to the key that signed the next token.
3. Confirming the root is signed by the configured trust anchor.
4. Checking that every token's scopes are covered by its parent's. A token with any scope its parent does not cover is rejected; the session gets the presented token's own scopes.
5. Using the earliest expiration in the chain.
6. Checking that the chain depth does not exceed the configured maximum.

This enables offline token issuance. A lighting operator can issue tokens to fixtures in the field without contacting the router. The router verifies the chain cryptographically when the fixture connects.

## Data Isolation with App Config

Token scopes control what operations a session can perform. App config goes further by controlling what data a session can see, even for addresses it has read access to.

App config provides three mechanisms:

### Write Rules

Server-side validation of write operations beyond scope checks. Write rules compare a write against the session's identity (the subject its token names) and against current state. They can enforce constraints like:

- Only the owner of a path, named by a path segment or a field in state, can write it.
- A field in the written value must match the writer's identity.
- A related state entry must exist before a write is allowed.
- The written value must contain a given field.
- Writes under a pattern are rejected unless they match a narrower sub-pattern.

See [Check Types](../reference/app-config-schema.md#check-types) for the full list.

Write rules are evaluated after scope checks and before the state store is updated. A rejected write returns an error to the client.

### Snapshot Visibility

Controls which state entries are included when a client receives a snapshot (on subscribe or late-join sync). Visibility rules can:

- Hide or show entries by address pattern, beyond what scopes allow.
- Show entries under a user's path only to that user, with an optional public sub-path (per-user isolation).
- Show entries only while a related state entry exists, such as a presence entry for a room.

This creates data isolation without requiring separate routers. A multi-tenant chat application can use visibility rules to ensure that users in room A never receive messages from room B, even if their token scopes technically cover both.

### Snapshot Transforms

Modifies state entries before delivery. A transform removes named fields from map values at matching addresses, for example password hashes or email addresses in user profiles.

Transforms are applied after visibility filtering and before delivery. The state store retains the full data; only the delivered snapshot is modified.

## End-to-End Encryption

CLASP supports optional E2E encryption via the `clasp-crypto` (Rust) and `@clasp-to/crypto` (JS) libraries. E2E encryption is a separate, additive layer on top of TLS and token auth.

**Key principle**: the router stays transparent. It never holds keys, never decrypts signal values. Encryption is client-side only.

E2E encryption uses AES-256-GCM for symmetric encryption, ECDH P-256 for key exchange, and HKDF-SHA256 for key derivation. Encrypted values flow through the router as opaque envelope objects. Peers exchange group keys over dedicated `/_e2e/` subpaths using ECDH-derived shared secrets, in messages signed by each peer's ECDSA P-256 identity key.

Features:
- Automatic key rotation (configurable interval, minimum 60s)
- Signed, addressed key exchange; TOFU (Trust On First Use) pinning of peer identity keys with callback
- A held group key is replaced only by a newer one from an already pinned peer
- Envelopes bound to address and sender (AES-GCM additional data)
- Replay protection via nonce tracking
- Timestamp validation on key announcements
- Multiple storage backends (Memory, IndexedDB, FileSystem)
- Password-gated group key distribution (an HMAC proof per message; the password is never published)
- Full Rust/JS cross-platform interop (JWK format)

See [E2E Encryption](../auth/e2e-encryption.md) for the full guide.

## Threat Model

| Threat | Mitigation |
|---|---|
| Eavesdropping | TLS on WebSocket (`--ws-tls` or a reverse proxy), QUIC (`--cert`, `--key`) and MQTT (`--mqtt-tls` with them), and WebRTC data channels, which use DTLS. The raw UDP, TCP and serial transports and OSC are not encrypted. E2E encryption for content confidentiality even from the router. |
| Man-in-the-middle | TLS certificate verification against the trusted certificate authorities of the platform. The clients have no certificate pinning. |
| Unauthorized access | Token authentication required in authenticated mode. Connections without valid tokens are rejected. |
| Token forgery | Ed25519 signature verification for signed, capability and entity tokens. A CPSK token is a random 128-bit value that is only valid if the relay issued it and still holds it in memory. |
| Scope escalation | Per-operation scope checks. A valid token with `read` scopes cannot perform `write` operations. |
| Replay attacks | Tokens are bearer credentials: whoever holds one can present it until it expires or, for CPSK and entity tokens, is revoked. Keep token lifetimes short and use TLS so tokens cannot be read in transit. The nonce in a capability token makes each signature unique but is not checked against reuse. E2E key exchange messages have nonce-based replay protection. |
| Federation hijacking | Namespace ownership enforced. A federated peer can only write to its declared namespace prefix. |
| Resource exhaustion | A relay-wide session limit (`--max-sessions`, 1000 by default), a limit on subscriptions per session (`--max-subscriptions`, 1000 by default), per-connection outbound queues bounded in messages and bytes (a peer with 8 MiB queued or a write stalled for 30 s is disconnected), a WebSocket message limit of one CLASP frame, and a 10 s deadline on the WebSocket handshake. Each session is limited to `--rate-limit` operations per second (1000 by default, with a burst of twice that; a BUNDLE counts its messages; MQTT and OSC clients included), with or without auth, and the auth endpoints are rate-limited per IP. There is no per-IP connection limit. |
| Data leakage | Snapshot visibility rules and transforms. Sensitive data redacted before delivery. E2E encryption prevents server-side data access. |
| Compromised router | E2E encryption ensures the router cannot read signal values. Router sees metadata only (addresses, timing, sizes). |

## Limits

What this model does not give you. [Limits](limits.md) covers the rest of the system.

- **Open by default.** Without `--auth-port` anyone who can reach the relay reads and writes everything, and without `--ws-tls` or a proxy the traffic is in the clear.
- **Delivery is best effort.** When a client reads slower than it is sent, its queue fills and messages are dropped or replaced by newer values (see [Backpressure and limits](../deployment/scaling.md#backpressure-and-limits)). Do not use the arrival of a message as proof of anything, and do not rely on every event reaching every subscriber.
- **Signed (`rtk_`) and capability (`cap_`) tokens cannot be revoked.** They work until they expire. Keep their lifetimes short. Removing a key (`--token-verify-key`, `--trust-anchor`) and restarting refuses every token it signed.
- **CPSK tokens are in memory.** A restart of the relay forgets all of them except the admin token, which it reads from its file. Users log in again, and devices need a token that survives: capability, entity or signed tokens.
- **The admin token does not expire** and grants everything. Whoever can read its file owns the relay.
- **No third-party security audit** has been done yet.
- **Not for safety functions.** Do not use CLASP for emergency stops, interlocks or anything else where a lost, late or forged message can hurt someone.

## Recommendations by Environment

| Environment | Recommended Setup |
|---|---|
| Local development | Open mode, no TLS. Fastest iteration. |
| Trusted LAN (studio, venue) | TLS enabled, CPSK auth optional. Protects data in transit. |
| Production, single tenant | TLS + CPSK auth + app config write rules + journal. Full auth with server-side validation. |
| Production, multi-tenant | TLS + capability tokens + entity registry + app config (write rules + visibility + transforms) + federation with namespace isolation. Full stack. |

Start with the simplest setup that meets your security requirements. Each layer is additive: you can enable TLS without auth, add CPSK auth later, and add app config after that, without changing client code.

## Next Steps

- [Architecture](./architecture.md): How the crates and components fit together.
- [Why CLASP](./why-clasp.md): The problems CLASP solves and comparisons with alternatives.
- [Capability Tokens](../auth/capability-tokens.md): Step-by-step guide to issuing and delegating capability tokens.
- [App Config Reference](../reference/app-config-schema.md): Configuration reference for write rules and visibility.
