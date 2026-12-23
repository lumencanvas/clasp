---
title: Easy Client SDK
description: Human-friendly CLASP client for JavaScript and TypeScript
order: 2
---

# Easy Client SDK

The `@clasp-to/sdk` package wraps `@clasp-to/core`: encrypted rooms, accounts on a relay with auth, discovery, and builders for relay, bridge and rule configs. If you only need to send and receive signals, use [`@clasp-to/core`](javascript.md).

## Installation

```bash
npm install @clasp-to/sdk
```

Needs a browser or Node.js 22 or later. On an older Node.js, see [WebSocket in Node.js](javascript.md#browser-vs-nodejs).

## Connect

```typescript
import clasp from '@clasp-to/sdk'

// Anonymous
const c = await clasp('ws://localhost:7330')

// Named with auth
const named = await clasp('ws://localhost:7330', {
  name: 'Light Controller',
  token: 'cpsk_...',
})

// Refuse to send anything unencrypted (see Encrypted Rooms)
const strict = await clasp('ws://localhost:7330', { encrypted: true })
```

## Pub/Sub

```typescript
await c.set('/lights/brightness', 0.8)
await c.get('/lights/brightness')     // -> 0.8

c.on('/lights/**', (val, addr) => console.log(addr, val))

// subscribe() is an alias for on()
c.subscribe('/sensors/**', (val, addr) => {}, { maxRate: 30, epsilon: 0.01 })

await c.emit('/cues/go', { scene: 'Act 2' })

c.stream('/sensors/accel', { x: 0.1, y: 0.2, z: 9.8 })
```

Both `set()` and `emit()` return `Promise<void>`. In an [encrypted room](#encrypted-rooms) the value is encrypted before sending, so `await` these calls to catch encryption errors. A write the relay refuses does not reject: the client logs it and keeps it for `getLastError()`.

### `get()` vs `cached()`

- `get(address)` returns the current value (a Promise): from the cache while a subscription keeps it current, otherwise from the server
- `cached(address)` returns the last value received via subscription (synchronous, may be `undefined`)

### Atomic Bundles

```typescript
c.bundle([
  { set: ['/a', 1] },
  { emit: ['/b', 'go'] },
])
```

## Accounts and Devices

A relay started with `--auth-port` has accounts. `register()`, `login()` and `guest()` return a `Device`: an id, a token, and `connect()`.

```typescript
import { Clasp } from '@clasp-to/core'
import { EasyClient } from '@clasp-to/sdk'

// A relay with auth refuses a connection without a token, so ask for one
// on a client that has not connected
const url = 'ws://localhost:7330'
const accounts = new EasyClient(new Clasp(url), url)

const hub = await accounts.register({ username: 'living-room', password: 'a long password' })
// or: await accounts.login({ username: 'living-room', password: 'a long password' })

const client = await hub.connect()
await client.set(`/users/${hub.id}/lamp`, 0.5)

// A guest has a token but no password. Keep the id and the secret to be the
// same guest next time.
const guest = await accounts.guest({ name: 'Visitor' })
const again = await accounts.guest({ name: 'Visitor', userId: guest.id, guestSecret: guest.guestSecret })

await hub.logout() // ends the token
```

The relay decides what a token may do, with the `scopes` in its [app config](../reference/app-config-schema.md). `{userId}` there stands for `device.id`:

```json
{ "scopes": ["read:/**", "write:/users/{userId}/**"] }
```

A client cannot ask for scopes. `device.scopes` is what the relay granted when its tokens are signed (`--token-signing-key`), and `undefined` otherwise. `logout()` cannot end a signed token, which lasts until it expires.

The auth server is expected 20 ports above the WebSocket port; pass `authUrl` if it is elsewhere.

There are no child devices, per-device scopes or device provisioning. For those, issue [capability tokens](../auth/capability-tokens.md) with `clasp token cap`.

## Encrypted Rooms

Values in a room are encrypted in your client, with a key only the members have.

```typescript
const room = await c.room('/chat/private', { password: roomSecret })
await room.set('/chat/private/messages/1', { text: 'hello', from: 'alice' })
room.on('/chat/private/messages/**', (msg) => console.log(msg))

// Make a new key every hour
await c.room('/chat/secure', { password: roomSecret, rotateKeys: '1h' })

// Decide what happens when a member's identity key changes
await c.room('/chat/verified', {
  password: roomSecret,
  onKeyChange: (peerId, oldFP, newFP) => {
    console.warn(`Key changed for ${peerId}`)
    return false // true accepts the new key
  },
})

// Leave
c.destroyRoom('/chat/private')
```

**Always set a password.** Without one, anyone who can write under the room's path joins and reads everything. Use a long random secret: the relay can try guesses against what members publish.

What is encrypted:

| Call | Under a room | Elsewhere | Elsewhere with `encrypted: true` |
|------|--------------|-----------|----------------------------------|
| `set()`, `emit()` with a payload | Encrypted | Plaintext | Rejects |
| `stream()`, `gesture()`, `timeline()`, `bundle()` | Throws | Plaintext | Throws |

`encrypted: true` encrypts nothing by itself: it makes every send outside a room fail, so nothing goes out readable by mistake. The relay always sees addresses, sizes and timing.

A member that joins later cannot read what was sent before it joined. Such values arrive as their envelope, an object with `_e2e: 1`. The same happens for a moment after a key rotation, until the new key arrives.

See [E2E Encryption](../auth/e2e-encryption.md) for the protocol, key exchange and key changes.

## Bridges

Generate bridge commands for any supported protocol:

```typescript
const osc = c.bridge('osc', { port: 9000 })
osc.command           // 'clasp bridge -b osc -a 0.0.0.0:9000 -r ws://...'
osc.toEnv()           // CLASP_BRIDGE_PROTOCOL=osc, CLASP_ROUTER=..., the variables clasp bridge reads
osc.toDockerCompose() // a service running `clasp bridge` configured by those variables

const mqtt = c.bridge('mqtt', {
  broker: 'mqtt://localhost:1883',
  topics: ['sensors/#'],
})

// The token is --token in .command and CLASP_TOKEN in toEnv() and toDockerCompose().
// Other users of a machine can see a command line, so prefer the environment.
const authed = c.bridge('osc', { port: 9000, token: 'cpsk_...' })

// DMX on a USB interface; `extra` passes any other protocol option
const dmx = c.bridge('dmx', { serial: '/dev/ttyUSB0', universe: 1, extra: { interface: 'enttec-pro' } })

// Art-Net in and out
const artnet = c.bridge('artnet', { universe: 3, output: '10.0.0.50:6454' })
```

The commands run [`clasp bridge`](../reference/clasp-cli.md#clasp-bridge) from the `clasp-cli` crate (`cargo install clasp-cli`, version 5.0 or later). For Docker, use an image that contains it and pass it as `image`. The `namespace`, `reconnect` and `subnet` options are ignored; pass `namespace` (any bridge) or `subnet` (Art-Net) in `extra` instead.

## Rules

`c.rule()` and `buildRuleJSON()` only build JSON: nothing is sent to the relay. Put the rules in a file and start a relay that has the `rules` feature with `--rules rules.json`.

```typescript
import { writeFileSync } from 'fs'

const highTemp = c.rule('high-temp-alert', {
  when: '/sensors/temp',
  above: 30,
  if: { '/system/alerts-enabled': true },
  then: [
    { set: ['/hvac/fan', true] },
    { emit: ['/alerts/high-temp', { msg: 'Too hot!' }] },
  ],
  cooldown: '60s',
})

const heartbeat = c.rule('heartbeat', {
  every: '30s',
  then: { emit: ['/system/heartbeat', { alive: true }] },
})

writeFileSync('rules.json', JSON.stringify({ rules: [highTemp, heartbeat] }))
```

The relay's rules engine has no session triggers and no `map`, `round` or `abs` transform, so `onSessionJoin`, `onSessionLeave` and those transforms make the rule builder throw (a relay given such a rule would not start). Several operators on one address (`{ gt: 1, lt: 5 }`) become one condition each.

### Condition Operators

- `{ '/path': value }`: equality check
- `{ '/path': { gt: 10 } }`: greater than
- `{ '/path': { lt: 5 } }`: less than
- `{ '/path': { gte: 0 } }`, `{ '/path': { lte: 100 } }`: at least, at most
- `{ '/path': { ne: 'off' } }`: not equal

Each address takes one operator: in `{ gte: 0, lte: 100 }` only `gte` is checked.

### Transform Types

`identity`, `scale`, `clamp`, `threshold` (`true` above its `value`, else `false`), `invert`. The builder also takes `map`, `round` and `abs`, which the relay refuses.

```typescript
c.rule('convert', {
  when: '/sensors/temp',
  then: {
    setFrom: ['/display/temp-f'],
    transform: { type: 'scale', factor: 1.8, offset: 32 },
  },
})
```

## Discovery

Find routers on the network:

```typescript
import { discover, discoverLocal, watch } from '@clasp-to/sdk'

// Without a rendezvous server, the same as discoverLocal()
const routers = await discover()
// [{ name: 'Local Router', url: 'ws://localhost:7330' }]

// Relays on this machine with an auth server: WebSocket ports 7330-7339,
// found by asking the auth port 20 above each for a guest token
const local = await discoverLocal({ timeout: 2000 })

// The devices registered with a relay's rendezvous server (--rendezvous-port).
// A relay with auth needs a token.
const stage = await discover({ rendezvousUrl: 'http://relay.example.com:7340', tag: 'stage', token })

// Watch for routers appearing/disappearing
const stop = watch((event) => {
  if (event.type === 'found') console.log('Found:', event.name)
  if (event.type === 'lost') console.log('Lost:', event.name)
}, { rendezvousUrl: 'http://rendezvous:7340', timeout: 5000 })

stop()
```

## RelayBuilder

Generate deployment configs without running a relay:

```typescript
import { RelayBuilder } from '@clasp-to/sdk'

const relay = new RelayBuilder()
  .port(7330)
  .authPort(7350)
  .appConfig({ scopes: ['read:/**', 'write:/users/{userId}/**'] })
  .corsOrigin('https://app.example.com')
  .tls('./cert.pem', './key.pem')
  .persist('./state.json', { interval: 30 })
  .mqtt(8883, { tls: true })  // MQTT over TLS with the certificate above
  .logLevel('info')

relay.toCommand()         // CLI command string
relay.toDockerCompose()   // Docker Compose YAML
relay.toKubernetes()      // K8s Deployment + Service YAML
relay.toSystemd()         // systemd unit file
```

The [SDK README](https://github.com/lumencanvas/clasp/tree/main/bindings/js/packages/clasp-sdk#builder-methods) lists the builder methods. To run a relay from a builder, see the [Relay Server SDK](relay-server.md).

## Type Exports

All types are re-exported from the SDK:

```typescript
import type {
  Value, SubscriptionCallback, Unsubscribe, SignalDefinition,
  ConnectOptions, SubscribeOptions, TimelineKeyframe,
  ClaspOptions, RegisterOptions, RoomOptions,
  RuleDefinition, RuleAction, RuleTransform,
  BridgeProtocol, BridgeOptions, RelayConfig,
} from '@clasp-to/sdk'

import { QoS } from '@clasp-to/sdk'
```

## Examples

Working examples in [`examples/js/`](https://github.com/lumencanvas/clasp/tree/main/examples/js):

| File | Description |
|------|-------------|
| `easy-client.js` | Connect, pub/sub, rule JSON, bridge commands |
| `easy-client-devices.js` | Register, log in, guests, log out |
| `easy-client-rooms.js` | Encrypted rooms, key rotation, TOFU |

## Next Steps

- [JavaScript SDK (Core)](javascript.md): lower-level `@clasp-to/core` API
- [Relay Server SDK](relay-server.md): manage relay servers from Node.js
- [E2E Encryption](../auth/e2e-encryption.md): encryption protocol details
- [Auth](../auth/README.md): tokens, scopes and capability delegation
