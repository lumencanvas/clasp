# clasp-crypto

[![crates.io](https://img.shields.io/crates/v/clasp-crypto.svg)](https://crates.io/crates/clasp-crypto)
[![docs.rs](https://docs.rs/clasp-crypto/badge.svg)](https://docs.rs/clasp-crypto)

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

E2E encryption add-on for the [CLASP](https://clasp.to) protocol. Provides client-side encryption that is transparent to the router: the router never holds keys or decrypts data.

## Features

- **AES-256-GCM** symmetric encryption for signal values
- **ECDH P-256** key agreement for secure key exchange
- **HKDF-SHA256** key derivation
- **ECDSA P-256** identity keys: announcements and key exchange messages are signed and addressed (wire v2)
- **TOFU** (Trust On First Use) pinning of peer identity keys; a group key is replaced only by a newer one from a pinned peer
- **Envelopes bound to address and sender** (AES-GCM additional data)
- **Password-gated rooms** with an HMAC proof per message (the password is never published)
- **Key rotation** on a configurable interval (minimum 60s), driven by `maybe_rotate()`, or by `CryptoClient` as it sends and on `tick_rotations()`
- **Replay protection** via nonce tracking
- **Timestamp validation** for stale announcement rejection
- **FileSystemKeyStore** for persistent key storage (behind `fs-store` feature)
- **Cross-platform interop** with `@clasp-to/crypto` (JS) via JWK format

## Quick Start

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
session.enable_encryption().await?;

// Encrypt
let envelope = session.encrypt("/myapp/signals/fader", r#"{"fader": 0.75}"#)?;

// Decrypt
let plaintext = session.decrypt("/myapp/signals/fader", &envelope).await?;
```

## Feature Flags

| Flag | Description |
|------|-------------|
| `client` | `CryptoClient` wrapper for transparent encrypt/decrypt over `clasp-client` |
| `fs-store` | `FileSystemKeyStore` for persistent key storage (requires tokio) |

## Documentation

See the [E2E Encryption Guide](https://github.com/lumencanvas/clasp/blob/main/docs/auth/e2e-encryption.md) for the full protocol description, key exchange flow, and security properties.

## License

Licensed under either of [Apache License, Version 2.0](../../LICENSE-APACHE) or [MIT license](../../LICENSE-MIT) at your option.
