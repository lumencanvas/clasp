---
title: Auth & Security
description: Authentication, authorization, and encryption in CLASP
order: 1
---

# Auth & Security

CLASP supports four token types for authentication and TLS for transport encryption. Auth is opt-in: leave it off on a trusted LAN, turn it on for production deployments.

## Token Types at a Glance

| Type | Prefix | Signing | Use Case | Enable Flags | Cargo Feature |
|------|--------|---------|----------|--------------|---------------|
| CPSK | `cpsk_` | None (random token held in relay memory) | Register/login/guest flow | `--auth-port 7350` | none |
| Signed | `rtk_` | Ed25519 | Register/login/guest flow in a cluster | `--auth-port 7350 --token-signing-key relay.key` | `caps` |
| Capability | `cap_` | Ed25519 | Delegatable access, offline issuance | `--auth-port 7350 --trust-anchor root.pub` | `caps` |
| Entity | `ent_` | Ed25519 | Device/service persistent identity | `--auth-port 7350 --registry-db registry.db` | `registry` |

Every token type needs `--auth-port`. Without it the relay runs in open mode and checks no tokens: given `--trust-anchor` or `--registry-db` it warns and lets every client in, as 4.5 did, and it refuses to start with `--token-signing-key`. The relay's default build has neither the `caps` nor the `registry` feature; build it with `--features caps,registry` (or `full`) to use those token types.

`--auth-port` serves `/auth/register`, `/auth/login`, `/auth/guest` and `/auth/logout`; `--no-register` and `--no-guest` turn the first and last off. The scopes of the tokens they issue come from the [app config](../server/app-config.md#scope-templates) scope templates, with `{userId}` filled in; clients cannot ask for scopes. With `--auth-port` and no app config, guest, registered and login tokens grant `read:/**` and `write:/**`, as in 4.5, and the relay logs a deprecation warning, unless both `--no-guest` and `--no-register` are given; then a login token grants nothing. Give `--app-config` with scope templates. A relay that should only accept capability, signed or entity tokens runs with both off.

## Scope Format

Every token carries scopes in the format `action:pattern`.

### Actions

| Action | Permits |
|--------|---------|
| `read` | subscribe, get |
| `write` | set and publish on the same paths |
| `admin` | everything `read` and `write` allow, plus the registry and journal REST APIs, and acting as a federation peer |
| `federation` | acting as a [federation](../server/federation.md#authentication) peer for namespaces inside the pattern; no reading or writing by itself |

A `write` scope does not allow reading (SUBSCRIBE or GET): a client that should both write and read a path needs a `read` scope for it too. This keeps write-only paths, such as another user's inbox, write-only. An `admin` scope covers both reading and writing, subscriptions included.

The registry (`/api/entities`) and journal (`/api/journal/*`) REST APIs, and `/auth/revoke`, are served on the admin port (`--admin-port`, 127.0.0.1 by default), not on the auth port. They check the bearer token against the CPSK store only, so they need a CPSK token with `admin:/**`, such as the one `--admin-token` creates. A narrower admin scope, even `admin:/*`, is refused.

A subscription pattern must fall entirely inside one `read` or `admin` scope: `read:/lighting/*` allows `/lighting/*` but not `/lighting/**`.

### Patterns

Patterns use path-style matching with two wildcard forms:

| Pattern | Matches |
|---------|---------|
| `read:/**` | Read access to all paths |
| `write:/lights/**` | Write access to every path below `/lights` (`/lights/a`, `/lights/a/b`), not `/lights` itself |
| `read:/sensors/*` | Read access to one level under `/sensors/` |
| `write:/app/alice/profile` | Write access to one exact path |

### Signal Types in Scopes

A `write` scope can be limited to the signal types it may write, listed in brackets and separated by `|`:

| Scope | Allows |
|-------|--------|
| `write[param]:/mixer/**` | SET under `/mixer/`, no PUBLISH |
| `write[event]:/cues/**` | PUBLISH events under `/cues/`, no SET |

List several types to allow each of them: `write[event|stream]:/input/**` allows PUBLISH of events and streams under `/input/`.

The types are `param` (a SET), `event`, `stream`, `gesture` and `timeline` (a PUBLISH of that signal type; a PUBLISH that names no type is an event). An MQTT publish is a param. A write scope without a list allows every type. The list only limits writing. Only `write` scopes take a list; `read[...]` and `admin[...]` are invalid.

The syntax works in every token type, in app config scope templates, and in `clasp token create --scopes`. A relay older than this feature rejects a typed scope instead of granting it.

## ValidatorChain

The relay dispatches incoming tokens by prefix to the appropriate validator:

- `cpsk_`: CPSK validator
- `rtk_`: Signed token validator (with `--token-signing-key`)
- `cap_`: Capability validator (with `--trust-anchor`)
- `ent_`: Entity validator (with `--registry-db`)
- Any other prefix, or one whose validator is not configured: rejected

The validators can run side by side. Each one claims only tokens with its own prefix, so the relay routes a token to the right one without configuration.

## Quick Example

Start a relay with CPSK auth, register a user, and connect. The scopes of the token come from the app config scope templates, not from the request:

```bash
# Start relay with auth
clasp-relay --auth-port 7350 --app-config app.json

# Register a user
curl -X POST http://localhost:7350/auth/register \
  -H 'Content-Type: application/json' \
  -d '{"username": "alice", "password": "secret"}'
# Returns: {"token": "cpsk_abc123...", "user_id": "u-...", "username": "alice"}
```

```javascript
// Connect with token
const client = await new ClaspBuilder('ws://localhost:7330')
  .withToken('cpsk_abc123...')
  .connect();
```

## Security Modes

| Mode | TLS | Auth | When to Use |
|------|-----|------|-------------|
| Open | No | No | Local development, trusted LAN |
| Encrypted | Yes | No | Trusted users, untrusted network |
| Authenticated | Yes | Yes | Production, public-facing deployments |

In open mode, any client can connect and access all paths. Adding TLS encrypts traffic but does not restrict access. Adding tokens on top of TLS provides both encryption and access control.

## Next Steps

- [CPSK Tokens](cpsk.md): register/login/guest authentication
- [Capability Tokens](capability-tokens.md): Ed25519 delegatable tokens
- [Entity Registry](entity-registry.md): persistent device and service identity
- [TLS Setup](tls.md): transport encryption
- [E2E Encryption](e2e-encryption.md): client-side end-to-end encryption
