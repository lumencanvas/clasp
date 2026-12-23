---
title: E2E Encryption
description: End-to-end encryption for CLASP values, so the router passes on what it cannot read
order: 6
---

# E2E Encryption

CLASP's E2E encryption module (`clasp-crypto` / `@clasp-to/crypto`) encrypts values in your client. The router never holds keys and never decrypts data; it passes on what it cannot read, and still sees addresses, sizes and timing. This is a separate layer from TLS transport encryption and token-based authentication.

## Quick Start

### JavaScript

```js
import { Clasp } from '@clasp-to/core'
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto'

const clasp = await Clasp.builder('ws://localhost:7330').connect()
const crypto = new CryptoClient(clasp, {
  identityId: 'device-1', // unique per member
  store: new MemoryKeyStore(),
})
const session = crypto.session('/myapp/signals', { passwordHash: roomSecret })
await session.start()
await session.enableEncryption() // the first member; the others call requestGroupKey()

await crypto.set('/myapp/signals/fader', 0.75)
```

Every member uses the same secret. Without one, anyone who can write under the path gets the key. [`encrypted-signals.js`](https://github.com/lumencanvas/clasp/blob/main/examples/js/encrypted-signals.js) is a working example with two members and an outsider.

[`@clasp-to/sdk`](../sdk/easy-client.md#encrypted-rooms) does this in one call: `await c.room('/myapp/signals', { password })`.

### Rust

```rust
use clasp_crypto::{E2ESession, E2ESessionConfig, MemoryKeyStore};
use std::sync::Arc;
use std::time::Duration;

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
// The announcement to publish at /myapp/signals/_e2e/pubkey/device-1
let announcement = session.enable_encryption().await?;
```

`E2ESession` is the protocol layer: your code publishes what it returns and passes it what arrives under `{base}/_e2e/`. The `CryptoClient` below (feature `client`) sends through a CLASP client.

## How It Works

### Key Exchange Flow

```
Alice (has group key)                   Router                    Bob (joining)
       |                                  |                           |
       | 1. publish signed announcement   |                           |
       |  SET {base}/_e2e/pubkey/alice    |                           |
       |--------------------------------->|                           |
       |                                  |                           |
       |                                  |  2. Bob announces (signed)|
       |                                  |  SET {base}/_e2e/pubkey/bob
       |                                  |<--------------------------|
       |                                  |                           |
       | 3. Alice checks Bob's signature, |                           |
       |    proof (if gated), TOFU pin    |                           |
       |<---------------------------------|                           |
       |                                  |                           |
       | 4. ECDH shared secret            |                           |
       | 5. Seal group key for Bob, sign  |                           |
       | 6. EMIT {base}/_e2e/keyex/bob    |                           |
       |--------------------------------->|                           |
       |                                  | 7. Deliver to Bob         |
       |                                  |-------------------------->|
       |                                  |                           |
       |                                  |  8. Check signature, that |
       |                                  |     it is for Bob, TOFU   |
       |                                  |  9. ECDH, open group key  |
       |                                  |                           |
       |          10. Both encrypt/decrypt with shared group key      |
```

`{base}` is the session's path, for example `/myapp/signals/_e2e/pubkey/alice`. Every member needs read access to `{base}/_e2e/**` and write access to `{base}/_e2e/pubkey/{its id}` and `{base}/_e2e/keyex/*`.

A subscription to `{base}/**` matches everything under `{base}`, not `{base}` itself, and it includes the `_e2e` messages. Put your values at a fixed depth and subscribe to that (`{base}/*`), or ignore addresses that contain `/_e2e/`.

### Cryptographic Primitives

| Primitive | Algorithm | Purpose |
|---|---|---|
| Symmetric encryption | AES-256-GCM | Encrypt/decrypt signal values |
| Key agreement | ECDH P-256 | Derive shared secrets for key exchange |
| Key derivation | HKDF-SHA256 | Derive AES keys from ECDH shared secrets |
| Digital signatures | ECDSA P-256 | Identity key: signs announcements and key exchange messages |
| Password proof | HMAC-SHA256 | Proves the room password per message without sending it |
| Fingerprinting | SHA-256 | TOFU pinning of identity keys |

### Identity Keys and Signed Messages (wire v2)

Each identity has a long-lived ECDSA P-256 identity key, created on first `start()` and kept in the key store. Everything a peer publishes for key exchange is signed by it:

- The announcement at `{base}/_e2e/pubkey/{id}`: `{v: 2, publicKey, identityKey, timestamp, proof?, sig}`. The signature covers the room, the id in the address, the time, and the ECDH key.
- The key exchange message at `{base}/_e2e/keyex/{toId}`: `{v: 2, fromId, toId, timestamp, senderPublicKey, identityKey, encryptedKey, iv, sig, proof?}`. The signature covers the room, both ids, the time, the sender's ECDH key and the sealed key. The sealed group key is also bound to room, sender and recipient as AES-GCM additional data.

A peer refuses a key exchange message that is not for it, not signed by the key in it, or (in a password-gated room) without a valid proof. It takes the first group key from any peer whose message checks out. After that it takes a replacement only from a peer whose identity key it pinned before that message, and only if the key is newer than the one it holds. A message it refuses pins nothing.

The ECDH key pair stays per session; the identity key is what peers pin, so a restart is not a key change.

### Envelope Format

Encrypted values flow through the router as normal CLASP values with the following structure:

```json
{
  "_e2e": 1,
  "v": 2,
  "from": "<sender identity id>",
  "ct": "<base64 ciphertext>",
  "iv": "<base64 IV, 12 bytes>"
}
```

The router treats this as an opaque map value and delivers it to subscribers unchanged. The ciphertext is bound to the address it is written to and to `from` (AES-GCM additional data), so `encrypt` and `decrypt` take the address: an envelope copied to another address, or with another `from`, does not decrypt. All members share the group key, so this stops outsiders from moving or reattributing messages; it does not stop one member from writing as another.

Wire v2 replaces v1 (CLASP 5.0). A v2 peer refuses v1 envelopes and messages, so upgrade every peer of a room together.

## Key Rotation

### Automatic Rotation

Set `rotationInterval` (JS, in ms) or `rotation_interval` (Rust, as `Duration`) to enable automatic rotation:

- **JS**: Timer-based via `setInterval`. Fires while the session is active.
- **Rust**: Poll-based via `maybe_rotate()`. Called automatically by `CryptoClient` before each `set_encrypted`/`emit_encrypted`, or manually via `tick_rotations()`.

Minimum interval: 60 seconds (enforced).

### Manual Rotation

Call `rotateKey()` (JS) or `rotate_key()` (Rust) at any time. The new key is distributed to all cached peers immediately.

### What Happens During Rotation

1. A new AES-256-GCM group key is generated.
2. The old key is securely zeroed.
3. The new key is persisted to the key store.
4. A fresh signed announcement is published.
5. The new group key is sealed, signed and sent to each cached peer.
6. Each peer takes it, because the sender is pinned and the key is newer.
7. Messages encrypted with the old key can no longer be decrypted.

## TOFU Verification

Trust On First Use: the first identity key seen from a peer is pinned, per room and peer id. If it changes, the `onKeyChange` callback is invoked:

- If the callback returns `true`, the new key is accepted and the TOFU record is updated.
- If it returns `false` or is absent, the key change is refused, and that peer gets no key and cannot replace yours. The Rust crate reports it as a `TofuViolation` error.

### UX Guidance

Show a warning when `onKeyChange` fires. Display the old and new fingerprints (hex groups of 4) and let the user decide. For automated systems, consider an out-of-band verification channel.

## Storage Backends

| Backend | Platform | Persistence | Use Case |
|---|---|---|---|
| `MemoryKeyStore` | Any | None (session only) | Testing, ephemeral sessions |
| `IndexedDBKeyStore` | Browser | IndexedDB | Web apps |
| `FileSystemKeyStore` | Rust (fs-store feature) | JSON files | CLI tools, servers, desktop apps |

### FileSystemKeyStore Layout

```
<base_dir>/
  group-keys/
    <sha256(session_id)>.json
  tofu/
    <sha256(record_id)>.json
```

The identity key is stored with the group keys under the reserved id `"\0identity:" + identity_id`. Files are created 0600 in 0700 directories.

Uses atomic writes (temp file + rename) for crash safety.

## Password-Gated Groups

Set `passwordHash` (JS) or `password_hash` (Rust) to the same secret on every member, for example a hash of the room password. In a gated room each announcement and key exchange message carries a proof: an HMAC-SHA256 over that message's signed fields, keyed from the secret with HKDF. The key holder sends the group key only to an announcement with a valid proof, and a joining peer takes a group key only from a message with one. The secret is never published, but the relay, and anyone who can read `{base}/_e2e/**`, can try guesses against a proof offline. Use a long random secret, not a short password. A proof copied from one message does not pass for another (new time, new ECDH key).

## Timestamp Validation and Replay Protection

### Announcement Timestamps

Set `maxAnnouncementAge` to reject stale public key announcements:
- Announcements older than the configured duration are rejected.
- Announcements more than 30 seconds in the future are rejected.
- Default: disabled (set to `None`/`undefined`). Recommended: 5 minutes (300000 ms).

### Replay Protection

Key exchange messages include a unique IV (nonce). The session tracks seen `{from_id}:{iv}` pairs and rejects duplicates. The nonce set is capped at 10,000 entries to bound memory.

## Security Properties

**What E2E encryption provides:**
- Confidentiality: only participants with the group key can read signal values.
- Integrity: AES-GCM authentication detects tampering.
- Forward secrecy on rotation: old keys are zeroed; compromising a new key does not reveal old messages.

**What E2E encryption does NOT provide:**
- Metadata privacy: the router sees addresses, timing, and message sizes.
- History for new members: a member that joins later cannot read values written before the current key.
- Authentication of the sender of a message: any participant with the group key can encrypt, and the envelope's `from` is bound against outsiders only. Key exchange is signed; messages are not.
- Membership control in an open room: anyone who can write to `{base}/_e2e/pubkey/` gets the key and becomes a pinned member. Gate with a password, or with relay write scopes on the `_e2e` paths.
- Protection against a compromised participant: a peer with the group key can share it.
- Deniability: messages can be attributed to the group key holder.

## CryptoClient Wrapper

For convenience, both platforms provide a `CryptoClient` wrapper that handles encryption/decryption transparently:

### JavaScript CryptoClient

The quick start above uses it. `set()`, `emit()` and `subscribe()` encrypt and decrypt for addresses under a session.

#### What is encrypted

| Call | Under a session with a key | Under a session without a key | Elsewhere |
|------|----------------------------|-------------------------------|-----------|
| `crypto.set()`, `crypto.emit()` with a payload | Encrypted | Rejects | Rejects, or plaintext with `allowPlaintext: true` |
| `crypto.emit()` without a payload | Sent as it is | Sent as it is | Sent as it is |
| Anything on the `Clasp` client itself | Plaintext | Plaintext | Plaintext |

Streams, gestures, timelines and bundles are never encrypted. The rooms of `@clasp-to/sdk` throw for them instead of sending plaintext.

`crypto.subscribe()` passes on a value that was written in plaintext as it is, and one it cannot decrypt as its envelope (an object with `_e2e: 1`), so check for that.

### Rust CryptoClient

```rust
use clasp_crypto::client::{CryptoClient, CryptoClientConfig};
use clasp_crypto::MemoryKeyStore;
use std::sync::Arc;

let client = Clasp::connect_to("ws://localhost:7330").await?;
let store = Arc::new(MemoryKeyStore::new());
let mut crypto = CryptoClient::new(client, CryptoClientConfig {
    identity_id: "device-1".into(),
    store,
    on_key_change: None,
    rotation_interval: None,
});
let session = crypto.session("/myapp/signals");
session.start().await?;
session.enable_encryption().await?;

// Encrypt and send through the inner client
crypto.set_encrypted("/myapp/signals/fader", "/myapp/signals", "0.75").await?;
```

See the [Rust crate README](https://github.com/lumencanvas/clasp/blob/main/crates/clasp-crypto/README.md) and [JS package README](https://github.com/lumencanvas/clasp/blob/main/bindings/js/packages/clasp-crypto/README.md) for full API details.

## Cross-Platform Interop

Rust and JS implementations use the same algorithms and wire formats, enabling interoperability:
- Keys are exchanged as JWK JSON (Web Crypto API format).
- Ciphertext and IVs are base64-encoded.
- TOFU fingerprints use canonical JSON + SHA-256 over JWK fields (`{crv, kty, x, y}`).
- HKDF info strings: `clasp-e2e-keyex-v1` (sealing key), `clasp-e2e-v2-proof` (password proof key).
- Signed and authenticated inputs are the UTF-8 of a JSON array starting with `"clasp-e2e-v2"` and the message kind. Signatures are ECDSA P-256 over SHA-256, 64 bytes r||s, base64.
- Shared test vectors (`crates/clasp-crypto/tests/vectors/e2e-v2.json`) are checked by both test suites.
- AES-GCM with 12-byte random IV.

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| Decryption returns null/error | Wrong group key (rotation happened) | Request the latest key via `requestGroupKey()` |
| TOFU violation | Peer's identity key changed (new device, lost key store) | Verify out-of-band, then accept via `onKeyChange` callback |
| Rotation not taken by a peer | Sender not pinned by that peer, or its clock is behind the held key's time | Check the sender announced to the peer; sync clocks |
| Messages from a 4.x peer do not decrypt | Wire v1 | Upgrade every peer of the room |
| Key exchange never completes | Peer not connected, different `basePath`, or different passwords | Check that both peers use the same `basePath` and secret, and that one of them has a key |
| `Not sent: ...` from `CryptoClient` (JS) | The address is outside every session, or the session has no key yet | See [What is encrypted](#what-is-encrypted) |
| Old messages fail after rotation | Expected behavior | Rotation invalidates old keys by design |
| `maxAnnouncementAge` rejections | Clock skew between peers | Increase the age tolerance or sync clocks |
