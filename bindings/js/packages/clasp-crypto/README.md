# @clasp-to/crypto

[![npm](https://img.shields.io/npm/v/@clasp-to/crypto.svg)](https://www.npmjs.com/package/@clasp-to/crypto)

E2E encryption add-on for [CLASP](https://clasp.to) protocol clients. Values are encrypted with AES-256-GCM in your client, and the router passes on what it cannot read. It still sees addresses, sizes and timing.

## Install

```bash
npm install @clasp-to/core @clasp-to/crypto
```

Peer dependency: `@clasp-to/core ^4.1.0`. Needs Node.js 22 or later, or a browser on a secure page (`https://` or localhost), where Web Crypto is available.

Key exchange is signed by a per-identity ECDSA P-256 key and addressed to one peer; envelopes are bound to their address and sender. This is wire v2, shared with the Rust crate `clasp-crypto`; v1 peers (4.x) are refused.

## Quick Start

```ts
import { Clasp } from '@clasp-to/core'
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto'

const clasp = await Clasp.builder('ws://localhost:7330').connect()
const crypto = new CryptoClient(clasp, {
  identityId: 'device-1', // unique per member
  store: new MemoryKeyStore(),
})

// Every member uses the same secret. Without one, anyone who can write under
// the path gets the key.
const session = crypto.session('/myapp/signals', { passwordHash: roomSecret })
await session.start()

// The first member makes the key
await session.enableEncryption()

await crypto.set('/myapp/signals/fader', 0.75)
await crypto.emit('/myapp/signals/trigger', { note: 60 })

crypto.subscribe('/myapp/signals/*', (data, address) => {
  console.log(address, data) // decrypted
})
```

The other members call `requestGroupKey()` instead of `enableEncryption()`, and can send once the session's `onGroupKey` option was called. [`encrypted-signals.js`](https://github.com/lumencanvas/clasp/blob/main/examples/js/encrypted-signals.js) shows both sides. `c.room()` in `@clasp-to/sdk` does all of this for you.

## What is encrypted

`CryptoClient` does not send plaintext by accident:

- `set()` and `emit()` encrypt under a session's path, and reject when that session has no key yet.
- Outside every session they reject too. Pass `allowPlaintext: true` to send those addresses unencrypted.
- `emit()` without a payload has nothing to encrypt, and is sent.
- Calls on the `Clasp` client itself, and its streams, gestures, timelines and bundles, are never encrypted.

## API

### CryptoClient

Wraps a `Clasp` instance for transparent encrypt/decrypt.

- `session(basePath, options?)`: get or create an `E2ESession`
- `set(address, value)`: encrypts, or rejects (see [What is encrypted](#what-is-encrypted))
- `emit(address, payload?)`: same behavior as `set()`
- `subscribe(pattern, callback, options?)`: decrypts envelopes before the callback; one it cannot decrypt arrives as it is. `maxRate` works; `epsilon` does nothing for encrypted values
- `close()`: destroys all sessions

### E2ESession

Manages key exchange and encryption for one group/room/channel.

- `start()`: load or create the identity key, subscribe to key exchange paths, load persisted key
- `enableEncryption()`: generate a new group key
- `requestGroupKey()`: request the group key from peers
- `encrypt(address, value)`: encrypt a string for `address` into an `E2EEnvelope`
- `decrypt(address, envelope)`: decrypt an `E2EEnvelope` received at `address` back to a string
- `rotateKey()`: generate a new key and distribute to peers (they take it because the sender is pinned and the key is newer)
- `removePeer(peerId)`: forget a peer's cached public key, so `rotateKey()` does not send the new key to it unasked
- `identityFingerprint()`: fingerprint of this identity's key, for out-of-band checks
- `destroy()`: clean up subscriptions and timers, and drop the keys it holds

### Storage Backends

- `MemoryKeyStore`: in-memory, for testing or ephemeral sessions
- `IndexedDBKeyStore`: browser-based persistent storage

## Documentation

See the [E2E Encryption Guide](https://docs.clasp.to/auth/e2e-encryption) for the full protocol description, key exchange flow, and security properties.

## License

MIT
