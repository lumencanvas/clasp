# @clasp-to/relay

Programmatic CLASP relay server for Node.js. Starts, watches and stops `clasp-relay` processes.

## Install

```bash
npm install @clasp-to/relay
```

The package starts the `clasp-relay` program, which it finds in one of these:

- A platform package (`@clasp-to/relay-darwin-arm64`, `-darwin-x64`, `-linux-x64`, `-linux-arm64`). These are not published yet: until they are, use one of the other ways.
- A binary you built: `cargo build --release` in [`deploy/relay`](https://github.com/lumencanvas/clasp/tree/main/deploy/relay). Put it on your PATH or set `CLASP_RELAY_BIN` to its path. That build has WebSocket and rendezvous only; add `--features full` for MQTT, OSC, QUIC, the journal, rules and the rest.

You can also run the relay with Docker, without this package: `docker run -p 7330:7330 ghcr.io/lumencanvas/clasp-relay:5.1.0`.

Needs Node.js 22 or later.

## Quick Start

```typescript
import { createRelay } from '@clasp-to/relay'

const relay = await createRelay({ port: 7330 })
console.log(`Relay running at ${relay.url}`)

// ... use the relay ...

await relay.stop()
```

## Builder API

Use the full `RelayBuilder` fluent API via callback:

```typescript
const relay = await createRelay(r => r
  .port(7330)
  .authPort(7350)
  .appConfig({ scopes: ['read:/**', 'write:/users/{userId}/**'] })
  .name('My Relay')
  .persist('./state.json')
  .verbose()
)
```

A relay with an auth port issues tokens, and needs to know what they may do. Give it an `appConfig` with `scopes`, or turn off guests and registration with `.noGuest().noRegister()` (`noGuest: true, noRegister: true`). Otherwise every guest and registered token grants `read:/**` and `write:/**`, as in 4.5, and the relay logs a warning.

Port `0` picks a free port for `port`, `authPort` and `healthPort`. Read it from `relay.url`, `relay.authUrl` and `relay.healthUrl`.

## Server API

```typescript
relay.url        // ws://localhost:7330, or wss:// with .tls(cert, key)
relay.authUrl    // http://localhost:7350 (or null)
relay.pid        // OS process ID
relay.stopped    // boolean
relay.logs       // recent log lines (up to 500)

relay.on('log', line => console.log(line))
relay.on('error', err => console.error(err))
relay.on('exit', (code, signal) => { ... })

await relay.stop()   // SIGTERM, then SIGKILL after 5 s (stop(ms) for another wait)
relay.kill()         // SIGKILL (force)
```

## Options

```typescript
const relay = await createRelay(config, {
  binary: '/path/to/clasp-relay',  // explicit binary path
  cwd: '/tmp',                     // working directory
  env: { RUST_LOG: 'debug' },      // extra env vars
  readyTimeout: 15_000,            // readiness timeout (ms)
  inherit: false,                  // pipe stdio to parent
})
```

## Binary Resolution

The binary is found in this order:
1. `options.binary` (explicit path)
2. `CLASP_RELAY_BIN` environment variable
3. Platform-specific npm package (`@clasp-to/relay-<platform>`)
4. PATH lookup (`which clasp-relay`)

## Documentation

See the [Relay Server SDK guide](https://docs.clasp.to/sdk/relay-server).
