# clasp-caps

Delegatable capability tokens with Ed25519 signatures for CLASP.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **Ed25519 Signatures**: tokens are signed, no shared secrets needed
- **Delegation Chains**: grant a token to a key, which delegates attenuated tokens from it (UCAN-style)
- **Verified Chains**: every link's signature, grantee and scopes are checked back to a trust anchor
- **Scope Attenuation**: child tokens can only narrow permissions, never widen them
- **Expiration Clamping**: child tokens cannot outlive their parent
- **Chain Depth Limits**: configurable maximum delegation depth
- **ValidatorChain Integration**: works alongside CPSK and Entity validators

## Installation

```toml
[dependencies]
clasp-caps = "5.0"
```

Requires Rust 1.89 or newer.

## Usage

### Create a Root Token

```rust
use clasp_caps::CapabilityToken;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;

// Generate a root keypair
let root_key = SigningKey::generate(&mut OsRng);

// Create a root token with admin access, valid for 24 hours
let expires = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs() + 86400;

let root_token = CapabilityToken::create_root(
    &root_key,
    vec!["admin:/**".to_string()],
    expires,
    None, // bearer token (no audience restriction)
)?;

// Encode for transmission
let wire = root_token.encode()?; // "cap_<base64url(msgpack)>"
```

`create_root` signs any scope strings, and `delegate` any its parent covers. To
refuse a scope a router would refuse (`write:**`, `read:lights`), as
`clasp token cap create` does, call `clasp_caps::check_scope` on each scope
first; it returns `CapError::InvalidScope`.

### Delegate a Token

A bearer token (no audience) is presented to a relay as is and cannot be
delegated. To delegate, the issuer grants a token to the delegate's public key.
A granted token is never accepted by a relay: the delegate signs a new token
from it with their own key.

```rust
// The delegate's keypair; the issuer only needs the public half
let alice_key = SigningKey::generate(&mut OsRng);
let alice_pub = alice_key.verifying_key().to_bytes().to_vec();

// Grant admin to Alice
let grant = CapabilityToken::create_root(
    &root_key,
    vec!["admin:/**".to_string()],
    expires,
    Some(alice_pub),
)?;

// Alice delegates a bearer token for a lighting panel: write to /lights/** only
let panel_token = grant.delegate(
    &alice_key,
    vec!["write:/lights/**".to_string()],
    expires,
    None, // bearer: present it to the relay
)?;

// Or Alice grants a narrower token to Bob, who can delegate again
let bob_key = SigningKey::generate(&mut OsRng);
let bob_grant = grant.delegate(
    &alice_key,
    vec!["read:/lights/room1/**".to_string()],
    expires,
    Some(bob_key.verifying_key().to_bytes().to_vec()),
)?;
```

Why bearer tokens cannot be delegated: a delegated token carries its parent in
full so the relay can check the parent's signature. If the parent were a bearer
token, anyone holding the child could present the parent and its wider scopes.

### Decode and Inspect

```rust
let decoded = CapabilityToken::decode(&wire)?;
assert_eq!(decoded.chain_depth(), 0); // root token
assert!(!decoded.is_expired());
decoded.verify_signature()?;
```

### Validate with Trust Anchors

```rust
use clasp_caps::CapabilityValidator;

let root_pubkey = root_key.verifying_key().to_bytes().to_vec();

let validator = CapabilityValidator::new(
    vec![root_pubkey], // trust anchors
    5,                 // max chain depth
);

// Implements clasp_core::security::TokenValidator
use clasp_core::security::TokenValidator;
match validator.validate(&wire) {
    clasp_core::security::ValidationResult::Valid(info) => {
        println!("Scopes: {:?}", info.scopes);
    }
    other => println!("Validation failed: {:?}", other),
}
```

## Token Wire Format

Tokens use the `cap_` prefix followed by URL-safe base64-encoded MessagePack:

```
cap_<base64url(msgpack(CapabilityToken))>
```

## Delegation Chain

```
  Grant (issuer: KeyA, audience: KeyB, scopes: admin:/**)
       │
       │  delegate() signed by KeyB: scope attenuation enforced
       ▼
  Grant (issuer: KeyB, audience: KeyC, scopes: write:/lights/**)
       │  proofs: [link to the KeyA grant]
       │
       │  delegate() signed by KeyC: expiration clamped to parent
       ▼
  Bearer token (issuer: KeyC, scopes: write:/lights/room1/**)
       proofs: [link to the KeyA grant, link to the KeyB grant]
```

A proof link carries the whole parent token apart from its own proofs (which
are the links before it), so the validator can check every signature. Links
written by clasp-caps 4.5 and earlier lack the parent's nonce and expiry; such
tokens are rejected and must be re-issued. Root tokens without an audience are
unaffected.

The validator checks:
1. **Trust anchor**: the first token in the chain was issued by a trust anchor
2. **Signatures**: every link and the token itself are signed by their issuers
3. **Grantee**: each link's audience is the key that signed the next token
4. **Scope subset**: each token's scopes are covered by its parent's
5. **Expiry**: the token expires at the earliest expiry along its chain
6. **Presentable**: the token itself has no audience (a grant is never presented)
7. **Subject**: every token in the chain has the root's subject
8. **Depth**: the chain is no longer than the configured maximum

## Configuration Reference

### CapabilityToken

| Field | Type | Description |
|-------|------|-------------|
| `version` | `u8` | Token version (currently `1`) |
| `issuer` | `Vec<u8>` | Issuer's Ed25519 public key (32 bytes) |
| `audience` | `Option<Vec<u8>>` | Key the token is granted to (`None` = bearer token) |
| `scopes` | `Vec<String>` | Scopes in `action:pattern` format |
| `expires_at` | `u64` | Expiration as Unix timestamp (seconds) |
| `nonce` | `String` | UUID v4 nonce. It makes each signature unique and serves as the token id; it is not checked against reuse, so a token can be presented again until it expires |
| `proofs` | `Vec<ProofLink>` | Delegation chain (empty for root tokens) |
| `signature` | `Vec<u8>` | Ed25519 signature (64 bytes) |
| `subject` | `Option<String>` | Identity the token acts for, set by the root issuer and kept by every delegation (`create_root_with_subject`) |

### CapabilityValidator

| Parameter | Type | Description |
|-----------|------|-------------|
| `trust_anchors` | `Vec<Vec<u8>>` | Trusted root issuer public keys (32 bytes each) |
| `max_depth` | `usize` | Maximum allowed delegation chain depth |

### Action Hierarchy

| Parent Action | Allowed Child Actions |
|---------------|----------------------|
| `admin` | `admin`, `write`, `read`, any custom |
| `write` | `write` only |
| `read` | `read` only |
| `federation` | `federation` only |
| custom | exact match only |

A write scope limited to signal types (`write[event|stream]:/input/**`) can
delegate a write scope limited to a subset of those types, never an unlimited
one. An unlimited write scope can delegate any typed write scope.

`write` does not delegate `read`. A relay lets a write scope neither GET nor
SUBSCRIBE (both need a read scope), so a delegated read scope would grant more
than its parent.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
