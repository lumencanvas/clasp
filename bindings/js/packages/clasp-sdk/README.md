# @clasp-to/sdk

A layer over [`@clasp-to/core`](https://www.npmjs.com/package/@clasp-to/core): encrypted rooms, accounts on a relay with auth, discovery, and builders for relay, bridge and rule configs. If you only need to send and receive signals, use `@clasp-to/core`.

```bash
npm install @clasp-to/sdk
```

Works in browsers and in Node.js 22 or later. On an older Node.js, which has no `WebSocket`, install `ws` and run `globalThis.WebSocket ??= WebSocket` with its `WebSocket` before you connect.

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

## Publish & Subscribe

```typescript
await c.set('/lights/brightness', 0.8)
await c.get('/lights/brightness')     // -> 0.8

c.on('/lights/**', (val, addr) => console.log(addr, val))

// subscribe() is an alias for on()
c.subscribe('/sensors/**', (val, addr) => {}, { maxRate: 30, epsilon: 0.01 })

await c.emit('/cues/go', { scene: 'Act 2' })

c.stream('/sensors/accel', { x: 0.1, y: 0.2, z: 9.8 })

// Atomic bundle
c.bundle([
  { set: ['/a', 1] },
  { emit: ['/b', 'go'] },
])
```

### `set()` and `emit()` are async

Both `set()` and `emit()` return `Promise<void>`. In an encrypted room, the value
must be encrypted before sending. Elsewhere the promise resolves once the
message is handed to the connection. `await` them to catch encryption errors.
A write the relay refuses does not reject: see `getLastError()`.

### `get()` vs `cached()`

- `get(address)` returns the current value (a Promise): from the cache while a subscription keeps it current, otherwise from the server
- `cached(address)` returns the last value received via subscription (synchronous, may be `undefined`)

## Subscribe Options

The `on()` and `subscribe()` methods accept optional `SubscribeOptions`:

```typescript
c.on('/sensors/temp', callback, {
  maxRate: 10,     // Max 10 updates/second
  epsilon: 0.1,    // Ignore changes smaller than 0.1
})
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

The relay decides what a token may do, with the `scopes` in its [app config](https://docs.clasp.to/reference/app-config-schema). `{userId}` there stands for `device.id`:

```json
{ "scopes": ["read:/**", "write:/users/{userId}/**"] }
```

A client cannot ask for scopes. `device.scopes` is what the relay granted when its tokens are signed (`--token-signing-key`), and `undefined` otherwise. `logout()` cannot end a signed token, which lasts until it expires.

The auth server is expected 20 ports above the WebSocket port; pass `authUrl` if it is elsewhere.

There are no child devices, per-device scopes or device provisioning. For those, issue [capability tokens](https://docs.clasp.to/auth/capability-tokens) with `clasp token cap`.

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

See [E2E Encryption](https://docs.clasp.to/auth/e2e-encryption) for the protocol, key exchange and key changes.

## Bridges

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

The commands run [`clasp bridge`](https://docs.clasp.to/reference/clasp-cli#clasp-bridge) from the `clasp-cli` crate (`cargo install clasp-cli`, version 5.0 or later). For Docker, use an image that contains it and pass it as `image`. The `namespace`, `reconnect` and `subnet` options are ignored; pass `namespace` (any bridge) or `subnet` (Art-Net) in `extra` instead.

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
  if (event.type === 'error') console.error('Poll error:', event.error)
}, { rendezvousUrl: 'http://rendezvous:7340', timeout: 5000 })

// Stop watching
stop()
```

## Relay Builder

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

relay.toCommand()         // CLI command string, with RUST_LOG for the log level
relay.toArgs()            // the relay's arguments as an array ({ inlinePaths: true } to name inline configs)
relay.toEnvVars()         // { RUST_LOG: 'info' }: the environment the relay needs
relay.toDockerCompose()   // Docker Compose YAML
relay.toKubernetes()      // K8s Deployment + Service YAML
relay.toSystemd()         // systemd unit file
relay.toAppConfigJSON()   // app config JSON string
relay.toRulesJSON()       // rules JSON string
```

### Builder Methods

| Method | Description |
|--------|------------|
| `port(n)` | WebSocket port (validates 0-65535) |
| `authPort(n)` | Auth HTTP port. Give it `appConfig` with scopes, or `noGuest()` and `noRegister()`: without either, every guest and login gets `read:/**` and `write:/**`, and the relay warns |
| `host(s)` | Bind address |
| `name(s)` | Relay name |
| `corsOrigin(s)` | CORS origins (string or array) |
| `verbose()` | Enable verbose logging |
| `logLevel(l)` | Set log level (error/warn/info/debug/trace) |
| `persist(path, opts?)` | Enable persistence |
| `journal(path)` | Enable journaling to a SQLite file, or `'memory'` |
| `tls(cert, key, opts?)` | Serve `wss://`. `{ websocket: false }` keeps the WebSocket port plain, behind a TLS proxy |
| `adminPort(n)` | Admin API on 127.0.0.1 (registry, journal, revocation) |
| `noGuest()`, `noRegister()` | Turn off guest tokens, registration |
| `mqtt(port, opts?)` | Enable MQTT. `{ tls: true }` serves it over TLS with the `tls()` certificate; plaintext with auth logs a warning unless `{ allowPlaintext: true }` |
| `osc(port, opts?)` | Enable OSC. With auth it logs a warning unless `{ allowUnauthenticated: true }` |
| `quic(port, cert, key)` | Enable QUIC |
| `federation(opts)` | Configure federation |
| `rendezvous(opts?)` | Enable discovery (`--rendezvous-port`, 7340 unless `port` is given) |
| `healthPort(n)`, `healthHost(s)` | `/healthz` and `/readyz` (relay default host 127.0.0.1) |
| `adminTokenPath(path)` | Admin token file |
| `tokenTtl(s)`, `maxSessions(n)`, `sessionTimeout(s)` | Token lifetime, client limit, idle timeout |
| `paramTtl(s)`, `signalTtl(s)`, `noTtl()` | Expiry of params and signal definitions |
| `capabilityTokens({ trustAnchors, maxDepth? })` | Accept capability tokens |
| `entityRegistry(path)` | Entity registry database |
| `drainTimeout(s)` | Graceful shutdown timeout |
| `appConfig(config)` | Set app config |
| `rules(rules)` | Set rules |
| `merge(other)` | Merge another builder |
| `fromConfig(config)` | Static: create from config object |

## Error Handling

`register()`, `login()`, `guest()` and `logout()` have timeouts, and reject with the status and the relay's message:

```typescript
try {
  await accounts.register({ username: 'living-room', password: 'a long password' })
} catch (err) {
  console.error(err.message) // 'Registration failed (409): ...' when the name is taken
}
```

A `set()` or `emit()` that the relay refuses does not reject. The client logs the error and keeps it for `getLastError()`.

## Type Exports

All types are re-exported from the SDK for convenience:

```typescript
import type {
  Value, SubscriptionCallback, Unsubscribe, SignalDefinition,
  ConnectOptions, SubscribeOptions, TimelineKeyframe,
  ClaspOptions, RegisterOptions, RoomOptions,
  RuleDefinition, RuleAction, RuleTransform,
  BridgeProtocol, BridgeOptions, RelayConfig,
} from '@clasp-to/sdk'

import { QoS } from '@clasp-to/sdk'
// QoS.Fire, QoS.Confirm, QoS.Commit
```

## API Reference

### `clasp(url, options?)`
Connect to a router. Returns `Promise<EasyClient>`.

Options: `name`, `token`, `encrypted` (refuse to send plaintext), `reconnect`, `authUrl`

### `EasyClient`
- `set(address, value)`: persistent param (async)
- `get(address)`: current value, from the server unless a subscription keeps the cache current (async)
- `on(pattern, callback, options?)`: subscribe
- `subscribe(pattern, callback, options?)`: alias for on()
- `inner`: the underlying `@clasp-to/core` client, for APIs EasyClient does not wrap, such as `subscribeResumable()` ([Event Replay](https://docs.clasp.to/core/replay))
- `emit(address, payload?)`: one-shot event (async)
- `stream(address, value)`: high-rate data
- `gesture(address, id, phase, payload?)`: touch/pen input
- `timeline(address, keyframes, options?)`: animation
- `bundle(messages, options?)`: atomic batch
- `register({ username, password, userId?, guestSecret? })`: create an account
- `login({ username, password })`: log in
- `guest({ name?, userId?, guestSecret? })`: guest token
- `room(basePath, options?)`: encrypted room
- `destroyRoom(basePath)`: destroy a specific room
- `bridge(protocol, options?)`: bridge command
- `rule(id, definition)`: build rule JSON for `--rules`
- `getLastError()`, `clearError()`: the last error the relay sent
- `close()`: disconnect

### `Device`
- `id`: the user id
- `token`, `name`
- `scopes`: granted scopes, `undefined` when the relay does not say
- `guestSecret`: for a new guest, proves the id is yours
- `connect()`: connect with this token
- `logout()`: end the token

### `Room`
- `set(address, value)`: encrypted set (async)
- `emit(address, payload?)`: encrypted emit (async)
- `on(pattern, callback)`: subscribe, decrypted
- `rotateKey()`: manual key rotation
- `removePeer(id)`: remove peer
- `destroyed`: whether it was destroyed; `c.room()` then joins again
- `destroy()`: cleanup

### `BridgeCommand`
- `command`: CLI string
- `toDockerCompose()`: Docker YAML
- `toEnv()`: env vars

### `RelayBuilder`
- All builder methods (see table above)
- `toCommand()`: CLI string
- `toArgs()`: arguments as an array
- `toEnvVars()`: `RUST_LOG` for the log level
- `toDockerCompose(options?)`: Docker YAML
- `toEnv()`: settings as `CLASP_*` lines for your own scripts; the relay does not read them
- `toKubernetes(options?)`: K8s YAML
- `toSystemd(options?)`: systemd unit
- `toAppConfigJSON()`: app config
- `toRulesJSON()`: rules config

### `RegistryClient`, `JournalClient`
Clients for the relay's admin API (`--admin-port`, with an admin token), on relays built with the registry and journal features. `create({ name, publicKey, type?, ... })` registers an entity by its Ed25519 public key.

### `discover(options?)`
Find routers: with `rendezvousUrl` (and `tag`, `token`), the devices a rendezvous server knows; without it, as `discoverLocal()`.

### `discoverLocal(options?)`
Find relays with an auth server on this machine, WebSocket ports 7330 to 7339.

### `watch(callback, options)`
Watch for routers appearing/disappearing.

### `buildRuleJSON(id, definition)`
Convert human-readable rule to JSON schema.

### `parseDuration(s)`
Parse duration string ('30s', '5m', '1h') to milliseconds.

## Running Tests

```bash
cd bindings/js/packages/clasp-sdk

# The integration and relay-live tests start their own relay when they find
# the binary (CLASP_RELAY_BIN, or a build in deploy/relay/target)
npx vitest run

# With coverage
npx vitest run --coverage
```

## License

MIT
