---
title: Entity Registry
description: Persistent Ed25519 identity for devices, users, and services
order: 4
---

# Entity Registry

The entity registry gives devices, users, and services persistent Ed25519 identities managed through a REST API. Entities are stored in SQLite and produce `ent_` tokens that the relay validates against the registry on each connection.

## Enable

Entity registry support requires the `registry` feature at build time:

```bash
cargo build --release --features registry
```

At runtime, specify the registry database and enable the auth port:

```bash
clasp-relay --auth-port 7350 --registry-db ./registry.db --no-guest --no-register \
  --admin-token ./admin.token --admin-port 7351
```

The registry REST API is served on the admin port (`--admin-port`), which listens on 127.0.0.1 unless `--admin-host` says otherwise. It is not served on the public auth port. Without `--admin-port` it is not served at all.

## Entity Types

| Type | Description |
|------|-------------|
| `device` | Hardware devices such as sensors, controllers, lights |
| `user` | Human users with persistent identity across sessions |
| `service` | Software services such as bridges, aggregators, dashboards |
| `router` | CLASP relay/router instances in federated deployments |

## Entity Status

An entity has one of three statuses: `active` (the default when it is created), `suspended` or `revoked`. Only an `active` entity can authenticate. The status endpoint sets any of the three, so a suspended or revoked entity is let in again by setting it back to `active`; delete the entity to remove it for good.

## Create an Entity

First, generate an Ed25519 keypair for the entity:

```bash
clasp token entity keygen --out entity.key
# Prints the entity ID and the public key (64 hex characters); the signing key is saved to entity.key
```

Then create the entity via the REST API. This requires an admin CPSK token:

```bash
curl -X POST http://localhost:7351/api/entities \
  -H 'Authorization: Bearer cpsk_admin...' \
  -H 'Content-Type: application/json' \
  -d '{
    "entity_type": "device",
    "name": "Temperature Sensor",
    "public_key": "<64 hex chars>",
    "tags": ["sensor", "temperature"],
    "namespaces": ["/sensors/**"],
    "scopes": ["write:/sensors/**", "read:/**"]
  }'
```

`tags`, `namespaces`, `scopes` and `metadata` (a map of strings) are optional. The CLI creates an entity with a name, type and key only: `clasp entity create --name "Temperature Sensor" --key entity.key --relay http://localhost:7351 --token <admin token>`.

Response (`201 Created`):

```json
{
  "id": "clasp:<base58-pubkey-prefix>",
  "entity_type": "device",
  "name": "Temperature Sensor",
  "status": "active",
  "tags": ["sensor", "temperature"],
  "namespaces": ["/sensors/**"],
  "scopes": ["write:/sensors/**", "read:/**"]
}
```

Empty `tags`, `namespaces`, `scopes` and `metadata` are left out of the response. A public key that is already registered gets 409.

The entity ID uses the format `clasp:<base58 of the first 16 bytes of the public key>`, derived from the entity's public key.

## List and Manage Entities

All management endpoints require an admin CPSK token.

**List entities:**

```bash
curl 'http://localhost:7351/api/entities?offset=0&limit=100' \
  -H 'Authorization: Bearer cpsk_admin...'
```

**Get by ID:**

```bash
curl http://localhost:7351/api/entities/clasp:abc123 \
  -H 'Authorization: Bearer cpsk_admin...'
```

**Update status:**

```bash
curl -X PUT http://localhost:7351/api/entities/clasp:abc123/status \
  -H 'Authorization: Bearer cpsk_admin...' \
  -H 'Content-Type: application/json' \
  -d '{"status": "revoked"}'
```

Answers 200 with no body.

**Delete:**

```bash
curl -X DELETE http://localhost:7351/api/entities/clasp:abc123 \
  -H 'Authorization: Bearer cpsk_admin...'
```

Answers 204, or 404 for an unknown ID. A request without a valid token gets 401, and one whose token lacks `admin:/**` gets 403.

## Mint Entity Tokens

Use the CLI to mint a token signed by the entity's private key. The entity ID is derived from the key, so there is no ID option; the CLI prints it after the token:

```bash
clasp token entity mint --key entity.key
# Output: ent_<base64url...>
```

The token contains the entity ID, the time it was minted, optionally an audience, and an Ed25519 signature over them. It is encoded as base64url-encoded MessagePack.

A relay accepts an entity token for 30 days after it was minted (`--entity-token-max-age`, in seconds), so a device mints a new one before then. A relay started with `--token-audience <NAME>` accepts only tokens minted for it:

```bash
clasp token entity mint --key entity.key --audience site-a
```

You can also inspect a token:

```bash
clasp token entity inspect ent_<token>
# Shows: entity ID, timestamp, signature
```

## Connecting with Entity Tokens

Pass the entity token when building a CLASP client connection.

**JavaScript:**

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('ent_<token>')
  .connect();
```

**Python:**

```python
client = Clasp('ws://localhost:7330', token='ent_<token>')
await client.connect()
```

**Rust:**

```rust
let client = Clasp::builder("ws://localhost:7330")
    .token("ent_<token>")
    .connect().await?;
```

## Token Validation

When a client presents an `ent_` token, the relay performs these checks:

1. Decode the token and extract the entity ID.
2. Look up the entity in the registry database.
3. Verify the entity's status is `active`.
4. Verify the Ed25519 signature against the entity's registered public key.
5. Check the token was minted within `--entity-token-max-age` (30 days by default) and not more than 5 minutes in the future.
6. With `--token-audience`, check the token names that audience.
7. Grant the entity's `scopes`. An entity with no scopes gets `admin:<namespace>/**` for each of its `namespaces` instead.

The session's subject is the entity ID.

If any check fails, the connection is rejected with an appropriate error.

## Next Steps

- [CPSK Tokens](cpsk.md): simpler register/login/guest authentication
- [Capability Tokens](capability-tokens.md): delegatable Ed25519 tokens for offline issuance
- [Security Model](../concepts/security-model.md): deep dive into CLASP's security architecture
