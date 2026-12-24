# clasp-identity

Unified Ed25519 identity for CLASP, DID, and libp2p.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

One keypair produces three interoperable identity formats:

- **CLASP EntityId**: `clasp:<base58>` (compatible with clasp-registry)
- **DID**: `did:key:z6Mk...` (W3C Decentralized Identifier, Ed25519 multicodec)
- **libp2p PeerID**: `12D3KooW...` (protobuf-encoded, identity multihash)

## Usage

```rust
use clasp_identity::Identity;

let id = Identity::generate();

println!("EntityId: {}", id.entity_id());
println!("DID:      {}", id.did());
println!("PeerID:   {}", id.peer_id());

// Sign and verify
let sig = id.sign(b"hello");
assert!(id.verify(b"hello", &sig));
```

## Why

CLASP uses Ed25519 for entity identity. DefraDB uses Ed25519 for peer identity and secp256k1 keys for access control. This crate gives one Ed25519 keypair its CLASP, DID and PeerID forms, and with the `secp256k1` feature derives a `DefraIdentity` (a secp256k1 key) from it for DefraDB's access control, so a single keypair works across both systems.

## No external dependencies on libp2p

PeerID encoding is implemented manually (protobuf + multihash + base58) to avoid pulling in the full libp2p dependency tree.

## License

MIT OR Apache-2.0
