---
title: Capability Tokens
description: Ed25519 delegatable capability tokens for CLASP
order: 3
---

# Capability Tokens

Capability tokens are Ed25519-signed, delegatable tokens inspired by UCAN. A root key signs tokens offline, a relay checks them with only the root's public key, and a key the root trusts can hand narrower tokens to others without contacting the relay. Every token carries its full chain of authority, which the relay verifies back to the root on each connection.

## Enable

Capability token support requires the `caps` feature at build time. The relay is its own Cargo project in `deploy/relay`:

```bash
cd deploy/relay
cargo build --release --features caps
```

At runtime, give the relay one or more trust anchors: the public keys whose tokens it accepts. Tokens are checked in authenticated mode, so `--auth-port` is needed as well:

```bash
clasp-relay --auth-port 7331 --trust-anchor ./root.pub --no-guest --no-register
```

Multiple trust anchors are supported:

```bash
clasp-relay --auth-port 7331 --trust-anchor a.pub --trust-anchor b.pub --no-guest --no-register
```

`--auth-port` also serves the register, login and guest endpoints. `--no-guest` and `--no-register` turn off the two that give a token to anyone who asks, which is what a relay meant only for capability tokens wants. Login stays on for existing accounts. To use guest or register, pass an [app config](../server/app-config.md#scope-templates): its scope templates are what their tokens grant. Without an app config and without both flags, guest, registered and login tokens grant `read:/**` and `write:/**`, as in 4.5, and the relay logs a warning.

## Generate Keys

Create an Ed25519 keypair for signing tokens, then write its public half to a file for the relay:

```bash
clasp key generate --out root.key
clasp key show root.key | xxd -r -p > root.pub
```

`root.key` is the private key; keep it on the machine that issues tokens. `root.pub` holds the 32 raw bytes of the public key and is all a relay needs. A relay also accepts the private key file as `--trust-anchor`, but logs a warning, since a relay holding the root key can be made to mint any token.

## Bearer Tokens and Grants

A token is one of two kinds, decided by whether it names an audience (a public key):

| Kind | Audience | Presented to a relay | Delegated |
|------|----------|----------------------|-----------|
| Bearer token | none | Yes: whoever holds it gets its scopes | No |
| Grant | a public key | No: the relay refuses it | Yes, by the holder of that key |

A delegated token carries its parent in full so the relay can check the parent's signature. If a bearer token could be delegated, anyone holding the child could rebuild the parent and present it with its wider scopes. A grant is safe to embed because the relay never accepts it on its own, and only its audience key can delegate from it.

## Create a Token

Mint a bearer token signed by the root key:

```bash
clasp token cap create \
  --key root.key \
  --scopes "write:/lights/**" \
  --expires 30d
# Output: cap_<base64url...>
```

This token can write anything under `/lights/` for 30 days. Reading those addresses (SUBSCRIBE or GET) needs a `read` scope as well; see [Scope Format](../auth/README.md#scope-format).

Add `--subject` to name who the token acts for:

```bash
clasp token cap create --key root.key --subject sensor-42 \
  --scopes "write:/devices/sensor-42/**"
```

The subject becomes the session's identity on the relay, which [app config write rules](../server/app-config.md) check. A token without a subject is refused on any path a write rule covers.

## Delegate a Token

To let someone else issue tokens, grant them a token to their public key. They delegate narrower tokens from it with their own key:

```bash
# Alice makes a key and sends you the public half (printed as "Public key")
clasp key generate --out alice.key

# You grant her write access to /lights
clasp token cap create \
  --key root.key \
  --scopes "write:/lights/**" \
  --audience <alice-public-key-hex> \
  --expires 30d
# Output: cap_<grant>

# Alice delegates a bearer token for a panel that drives zone 1 only
clasp token cap delegate cap_<grant> \
  --key alice.key \
  --scopes "write:/lights/zone1/**" \
  --expires 7d
# Output: cap_<panel-token>

# Or a grant to Bob, who can delegate again
clasp token cap delegate cap_<grant> \
  --key alice.key \
  --scopes "write:/lights/zone2/**" \
  --audience <bob-public-key-hex>
```

`--key` is always the delegator's own key: the one the parent was granted to. No server round trip is needed, and the root key is not involved after the first grant.

## Delegation Rules

The relay checks every link of the chain. Each delegation must satisfy:

| Rule | Description |
|------|-------------|
| Grantee | Each token is signed by the key its parent was granted to |
| Scope subset | Each child scope is covered by a parent scope with the same or a narrower pattern |
| Actions | `admin` covers any action; `write` covers only `write`; `read` covers only `read` |
| Signal types | A write scope limited to signal types covers only a subset of them |
| Subject | Set by the root token and unchanged through the chain |
| Expiration | A child cannot outlive its parent; the token expires at the earliest expiry in its chain |
| Chain depth | At most 5 delegations by default |

`write` does not delegate `read`. A write scope allows neither GET nor SUBSCRIBE, so a delegated read scope would grant more than its parent. A parent with `write:/lights/**` can delegate `write:/lights/zone1/**` or `write[param]:/lights/**`, but not `read:/lights/**`, `admin:/lights/**` or `write:/sensors/**`.

Configure the maximum chain depth:

```bash
clasp-relay --auth-port 7331 --trust-anchor root.pub --cap-max-depth 3 --no-guest --no-register
```

## Signal-Type Scopes

A write scope can be limited to the signal types it may write, listed in brackets and separated by `|`:

```bash
clasp token cap create --key root.key \
  --scopes "write[param]:/mixer/**,write[event|stream]:/input/**"
```

This token can SET params under `/mixer/` and PUBLISH events and streams under `/input/`, and nothing else. The same syntax works in every kind of token; see [Signal Types in Scopes](../auth/README.md#signal-types-in-scopes).

## Inspect and Verify

Examine a token's contents without verifying the chain:

```bash
clasp token cap inspect cap_<token>
# Shows: issuer, audience, subject, scopes, expiration, chain depth
```

Verify the whole chain against a trust anchor, as a relay would. `--trust-anchor` takes a key file as the relay reads it (the 32-byte `root.pub` or the root signing key file) or the root public key as 64 hex characters (`--max-depth`, default 5, as `--cap-max-depth`):

```bash
clasp token cap verify cap_<token> --trust-anchor root.pub
clasp token cap verify cap_<token> --trust-anchor $(clasp key show root.key)
```

## Using Capability Tokens

Connect to a relay with a bearer capability token the same way as any other token type:

**JavaScript:**

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('cap_<token>')
  .connect();
```

**Python:**

```python
client = Clasp('ws://localhost:7330', token='cap_<token>')
await client.connect()
```

**Rust:**

```rust
let client = Clasp::builder("ws://localhost:7330")
    .token("cap_<token>")
    .connect().await?;
```

## How It Works

The token is base64url-encoded MessagePack holding the token and, for a delegated token, one proof link per ancestor. When a client presents a `cap_` token, the relay checks that:

1. The token has no audience (a grant is never presented).
2. The first token in the chain was issued by a trust anchor.
3. Every link and the token itself carry a valid Ed25519 signature from their issuer.
4. Each link was granted to the key that signed the next token.
5. Each token's scopes are covered by its parent's, and the subject never changes.
6. Nothing in the chain has expired. The session closes when the earliest expiry passes.
7. The chain is no deeper than the configured maximum.

If any check fails, the connection is rejected.

A capability token cannot be revoked. It is valid until it expires, so give tokens short lifetimes. To cut off every token of a root key at once, restart the relay without that `--trust-anchor`.

## Upgrading from 4.5

- Delegated tokens made by clasp 4.5 or earlier are rejected. Their proof links leave out the parent's expiry and nonce, so the parent's signature cannot be checked. Re-issue them: grant the delegate a token with `--audience`, then delegate from it.
- Root tokens without an audience work unchanged.
- A root token with an audience is now a grant, so a relay no longer accepts it when presented. Delegate a bearer token from it with the audience key.
- A token can no longer delegate `read` from `write`.
- A capability token without a subject is refused on paths an app config write rule covers. Issue it with `--subject`.

## Use Cases

**IoT device provisioning.** A factory holds the root key and mints per-device tokens offline. Each device gets a token scoped to its own namespace and named after itself, for example `--subject sensor-42 --scopes "write:/devices/sensor-42/**"`. No network access to the relay is needed during provisioning.

**Temporary access delegation.** An admin grants an installer a token to their key; the installer delegates short-lived tokens to the panels they set up, each limited to the paths that panel drives.

**Third-party integrations.** Grant a visualization service read-only access to sensor data (`read:/sensors/**`) without exposing write capabilities or other namespaces. A control surface can get `write[param]:/mixer/**`, so it can move faders but not fire events.

## Next Steps

- [Entity Registry](entity-registry.md): persistent identity for devices and services
- [CPSK Tokens](cpsk.md): simpler register, login and guest authentication
- [Security Model](../concepts/security-model.md): deep dive into CLASP's security architecture
