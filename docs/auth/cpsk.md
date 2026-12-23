---
title: CPSK Tokens
description: Register, login, and guest authentication with CPSK tokens
order: 2
---

# CPSK Tokens

CPSK (Client Pre-Shared Key) tokens are the simplest auth method in CLASP. Enable an HTTP auth server on the relay, register users with passwords, and connect with the returned tokens. Passwords are hashed with argon2 before storage.

## Enable

Start the relay with the `--auth-port` flag to enable the auth HTTP server:

```bash
clasp-relay --auth-port 7350 --app-config ./config/app.json
```

The scopes of every token the auth endpoints issue come from the app config's [scope templates](../server/app-config.md#scope-templates), with `{userId}` replaced by the user's id. Clients cannot choose their scopes. With `--auth-port` and no app config, guest, registered and login tokens grant `read:/**` and `write:/**`, as in 4.5, and the relay logs a deprecation warning, unless `--no-guest` and `--no-register` turn both of those endpoints off. A token issued without scope templates (a login, with both off) grants nothing.

Additional options:

| Flag | Default | Description |
|------|---------|-------------|
| `--auth-db` | `relay-auth.db` | SQLite database file for user accounts. Tokens are not stored in it. |
| `--cors-origin` | any origin | Comma-separated allowed origins for CORS. When unset, CORS is permissive (any origin), which is for development only. |
| `--trusted-proxy` | none | Address or CIDR block of a reverse proxy such as Caddy (repeatable). The rate limits then count the client named in `X-Forwarded-For` instead of the proxy; without it, every client behind the proxy shares one limit. IPv6 clients are counted per /64. |
| `--token-ttl` | `86400` | Token lifetime in seconds (default 1 day). Every token expires: 0 is read as a year, with a warning (4.5: never). |
| `--token-audience` | none | Name of the deployment, written into the signed tokens this relay issues and required in the signed and entity tokens it accepts, so a token for one deployment is refused by another. |
| `--token-recheck` | `15` | Seconds between revalidations of connected sessions' tokens (0 = never) |
| `--admin-token` | none | Path to admin token file (auto-generated if missing) |

A token is checked again after the connection is open. A session closes with error 302 the moment its token expires, so a client holding a one-day token is disconnected after one day and must log in again. Every `--token-recheck` seconds the relay also revalidates each connected session's token. It closes the session if the token now grants different scopes (error 301), or if the token is revoked or unknown on two checks in a row (error 300), so a revoked token is cut off within about 30 seconds by default. The second check keeps a single failed lookup in a token store from disconnecting everyone. The same applies to MQTT clients, which send the token as their password.

## Signed tokens for a cluster

A CPSK token lives in the memory of the relay that issued it. In a [cluster](../deployment/cluster.md), a client that logs in on one pod and connects to another is rejected, and every token is lost when its pod restarts.

Give every pod the same signing key and the auth endpoints issue signed tokens instead:

```bash
clasp key generate --out token.key      # once; distribute it like a password
clasp-relay --auth-port 7350 --app-config app.json --token-signing-key token.key ...
```

A signed token (`rtk_...`) carries the user id, the scopes and the expiry, signed with the key. Any pod with the key accepts it, with no shared store, and it survives restarts. The user id travels with it, so app config write rules and snapshot filters work as they do with CPSK tokens. Clients use it exactly like a CPSK token.

What changes:

- A signed token cannot be revoked. It stays valid until it expires, so keep `--token-ttl` short enough for your needs.
- Anyone with the key can issue tokens with any scopes. Keep the key file as secret as the admin token.
- To rotate the key, start pods with the new `--token-signing-key` and the old key as `--token-verify-key`. Remove the old key once tokens signed with it have expired.

The admin token stays a CPSK token: each pod reads it from its `--admin-token` file, so give every pod the same file. Requires a relay built with the `caps` feature.

## Register

Create a new user account.

```bash
curl -X POST http://localhost:7350/auth/register \
  -H 'Content-Type: application/json' \
  -d '{
    "username": "alice",
    "password": "secure-password"
  }'
```

Response:

```json
{
  "token": "cpsk_<32 hex characters>",
  "user_id": "u-1733400000000-a1b2c3d4",
  "username": "alice"
}
```

The username must be 2 to 32 characters and the password at least 6 (400 otherwise). A username that differs from an existing one only in ASCII case is refused with 409. A guest who signs up keeps its id by sending it as `user_id` together with the `guest_secret` the relay issued with it; any other `user_id` is refused with 409 (400 if it is not 1 to 64 letters, digits, `-` or `_`). Without `user_id` the relay generates an id. The token's scopes come from the scope templates with `{userId}` set to the user id. With `--token-signing-key` the token is an `rtk_` signed token instead.

The password is hashed with Argon2id before storage. The plaintext password is never persisted.

## Login

Authenticate an existing user.

```bash
curl -X POST http://localhost:7350/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"username": "alice", "password": "secure-password"}'
```

Returns the same format as register. A new token is issued on each login.

## Guest

Create a guest session with no username or password.

```bash
curl -X POST http://localhost:7350/auth/guest \
  -H 'Content-Type: application/json' \
  -d '{"name": "visitor"}'
```

`name` is optional: a display name, which may not match a registered username. The response has the same shape as register, with the display name in `username`, plus a `guest_secret` when the relay creates a new guest id:

```json
{
  "token": "cpsk_<32 hex characters>",
  "user_id": "u-1733400000000-a1b2c3d4",
  "username": "visitor",
  "guest_secret": "<64 hex characters>"
}
```

The relay chooses every guest id. To come back as the same guest, send `user_id` and `guest_secret` together; the secret is sent only once, so the client keeps it. A `user_id` the relay did not issue, or one sent without its secret, is refused with 409, since guest ids are public (presence shows them). Guests unseen for 90 days are forgotten.

A guest token gets the same scope templates as a registered user, with `{userId}` set to the guest's id. There is no separate guest scope set; `--no-guest` turns the endpoint off (and `--no-register` the register endpoint). To limit what guests can reach, write the scope templates around `{userId}` so each identity only reaches its own paths.

## Logout and Revoke

A client ends its own token early:

```bash
curl -X POST http://localhost:7350/auth/logout -H 'Authorization: Bearer cpsk_...'
# {"revoked": 1}
```

An admin token (`admin:/**`, such as the `--admin-token` one) revokes every token of a user. This route is on the admin port (`--admin-port`, 127.0.0.1 by default), not the auth port:

```bash
curl -X POST http://localhost:7351/auth/revoke \
  -H 'Authorization: Bearer <admin token>' \
  -H 'Content-Type: application/json' \
  -d '{"subject": "u-1733400000000-a1b2c3d4"}'
# {"revoked": 2}
```

Both act on the CPSK tokens this relay holds. A session connected with a revoked token is closed at the next token recheck (`--token-recheck`). A signed `rtk_` token cannot be revoked; it lasts until it expires, so keep `--token-ttl` short with `--token-signing-key`. Expired CPSK tokens are dropped from memory every minute.

## Connecting with a Token

Pass the token when building a CLASP client connection.

**JavaScript:**

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('cpsk_abc123...')
  .connect();
```

**Python:**

```python
client = Clasp('ws://localhost:7330', token='cpsk_abc123...')
await client.connect()
```

**Rust:**

```rust
let client = Clasp::builder("ws://localhost:7330")
    .token("cpsk_abc123...")
    .connect().await?;
```

## Scope Enforcement

Every operation is checked against the token's scopes at the relay. If a client attempts an operation outside its allowed scopes, the relay rejects it with an error.

```javascript
// Token has scopes: ["read:/**", "write:/app/alice/**"]

await client.set('/app/alice/status', 'online');   // allowed
await client.get('/sensors/temperature');            // allowed (read:/**)
await client.set('/admin/config', 'value');          // rejected: no write scope for /admin/**
```

A `write` scope allows SET and PUBLISH on its paths, but not SUBSCRIBE or GET: a client that should read a path it writes needs a `read` scope for it too. An `admin` scope allows everything `read` and `write` allow, subscriptions included.

## Rate Limits

The auth HTTP endpoints are rate-limited to prevent brute-force attacks:

| Endpoint | Default Limit |
|----------|---------------|
| `/auth/login` | 5 failed attempts per 60 seconds per IP; a successful login does not reset it |
| `/auth/register` | 10 attempts per 60 seconds per IP |
| `/auth/guest` | Shares the register limit: 10 per 60 seconds per IP |

A rate-limited request gets HTTP 429. Failures against one username do not lock it: once it has 5 in the window, each further login for it waits first (250 ms, doubling to 8 s), and a successful login ends the wait. A login for a username that does not exist takes as long as one with a wrong password. Password hashing runs at most one per CPU core at a time; a request that cannot start within 10 seconds gets HTTP 503. The limits are set in the app config file. See [rate_limits](../reference/app-config-schema.md#rate_limits) for details.

## Admin Token

The `--admin-token` flag points to a file containing (or that will contain) an admin token with `admin:/**` scope:

```bash
clasp-relay --auth-port 7350 --admin-token ./admin.token --no-guest --no-register
```

If the file does not exist, the relay generates a new admin token and writes it to the file with `0600` permissions. If the file exists but does not hold a `cpsk_` token, the relay logs a warning and runs without an admin token; delete the file to have a new one written. This token is required for managing the entity registry and other admin operations.

## Next Steps

- [Capability Tokens](capability-tokens.md): Ed25519 delegatable tokens for offline issuance
- [Entity Registry](entity-registry.md): persistent identity for devices and services
- [App Config Schema](../reference/app-config-schema.md): scope templates and rate limit configuration
