---
title: Auth & Security
description: Authentication, authorization, and encryption in CLASP
order: 1
---

# Auth & Security

CLASP supports three token types for authentication and TLS for transport encryption. Auth is opt-in -- disable it for trusted LANs, enable it for production deployments.

## Token Types at a Glance

| Type | Prefix | Signing | Use Case | Enable Flag |
|------|--------|---------|----------|-------------|
| CPSK | `cpsk_` | Pre-shared key | Register/login/guest flow | `--auth-port 7350` |
| Capability | `cap_` | Ed25519 | Delegatable access, offline issuance | `--trust-anchor anchor.pub` |
| Entity | `ent_` | Ed25519 | Device/service persistent identity | `--registry-db registry.db` |

## Scope Format

Every token carries scopes in the format `action:pattern`.

### Actions

| Action | Permits |
|--------|---------|
| `read` | subscribe, get |
| `write` | set, publish, and get on the same paths |
| `admin` | full access including registry API |

A `write` scope does not allow subscribing: a client that should both write and watch a path needs a `read` scope for it too. This keeps write-only paths, such as another user's inbox, write-only.

### Patterns

Patterns use path-style matching with two wildcard forms:

| Pattern | Matches |
|---------|---------|
| `read:/**` | Read access to all paths |
| `write:/lights/**` | Write access to `/lights/` and all descendants (recursive) |
| `read:/sensors/*` | Read access to one level under `/sensors/` |
| `write:/app/alice/profile` | Write access to one exact path |

### Signal Types in Scopes

A `write` scope can be limited to the signal types it may write, listed in brackets and separated by `|`:

| Scope | Allows |
|-------|--------|
| `write[param]:/mixer/**` | SET under `/mixer/`, no PUBLISH |
| `write[event]:/cues/**` | PUBLISH events under `/cues/`, no SET |

List several types to allow each of them: `write[event|stream]:/input/**` allows PUBLISH of events and streams under `/input/`.

The types are `param` (a SET), `event`, `stream`, `gesture` and `timeline` (a PUBLISH of that signal type; a PUBLISH that names no type is an event). An MQTT publish is a param. A write scope without a list allows every type. The list only limits writing: the scope still allows GET on its paths. Only `write` scopes take a list; `read[...]` and `admin[...]` are invalid.

The syntax works in every token type, in app config scope templates, and in `clasp token create --scopes`. A relay older than this feature rejects a typed scope instead of granting it.

## ValidatorChain

The relay dispatches incoming tokens by prefix to the appropriate validator:

- `cpsk_` --> CPSK validator
- `cap_` --> Capability validator
- `ent_` --> Entity validator
- Unknown prefix --> rejected

All three validators can run simultaneously. The relay inspects the token prefix and routes to the correct one without configuration.

## Quick Example

Start a relay with CPSK auth, register a user, and connect:

```bash
# Start relay with auth
clasp-relay --auth-port 7350

# Register a user
curl -X POST http://localhost:7350/auth/register \
  -H 'Content-Type: application/json' \
  -d '{"username": "alice", "password": "secret", "scopes": ["read:/**", "write:/app/**"]}'
# Returns: {"token": "cpsk_abc123...", "session_id": "...", "scopes": [...]}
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

- [CPSK Tokens](cpsk.md) -- register/login/guest authentication
- [Capability Tokens](capability-tokens.md) -- Ed25519 delegatable tokens
- [Entity Registry](entity-registry.md) -- persistent device and service identity
- [TLS Setup](tls.md) -- transport encryption
- [E2E Encryption](e2e-encryption.md) -- client-side end-to-end encryption
