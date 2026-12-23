---
title: JavaScript SDK
description: Build CLASP clients with JavaScript and TypeScript
order: 1
---

# JavaScript SDK

The `@clasp-to/core` package provides a WebSocket client for connecting to a CLASP router from Node.js and browsers. It handles connection management, state operations, subscriptions with wildcard patterns, all five signal types, and automatic reconnection.

## Installation

```bash
npm install @clasp-to/core
```

Needs a browser or Node.js 22 or later; see [below](#browser-vs-nodejs) for older versions. For encrypted rooms, accounts and config builders, see the [Easy Client SDK](easy-client.md). For the shortest start, see [Two Browser Tabs](../getting-started/two-browser-tabs.md).

## Connecting

Use `ClaspBuilder` to configure and connect a client:

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .withReconnect(true, 3000)   // enabled, interval in ms
  .connect();

console.log('Connected, session:', client.session);
```

All builder methods are chainable. The builder also supports short-form aliases:

| Builder Method | Alias | Description |
|---|---|---|
| `.withName(name)` | `.name(name)` | Client display name |
| `.withToken(token)` | `.token(token)` | Auth token |
| `.withReconnect(bool, ms?)` | `.reconnect(bool)` | Enable auto-reconnect; the optional second argument sets the interval |
| (none) | `.reconnectInterval(ms)` | Delay between reconnect attempts |
| `.withFeatures(list)` | `.features(list)` | Signal types to announce in HELLO; the default is `param`, `event` and `stream` |

`connect()` returns a `Promise<Clasp>` that resolves once the WebSocket handshake and CLASP HELLO exchange complete.

`client.server` holds what the router said about itself in its WELCOME: `{ name, version, features }`, or `null` before the first connection. A router with an event log lists `resume` (resumable subscriptions get what they missed); a 5.0 router lists `getid`. It is updated on each reconnect.

```javascript
if (!client.server?.features.includes('resume')) {
  console.warn('This relay keeps no event log; missed events are not replayed.');
}
```

## Setting and Getting State

State is the primary data model in CLASP. Values set at an address persist on the router and are delivered to late joiners.

```javascript
// Write state
client.set('/lights/brightness', 0.8);
client.set('/lights/color', { r: 255, g: 100, b: 0 });

// Read state from the router (async round-trip)
const brightness = await client.get('/lights/brightness');
console.log(brightness); // 0.8

// undefined if the router says nothing is set there (get() rejects instead).
// A 5.0 router answers at once; an older one does not answer, and both
// reject with "Timeout" after 5 s.
const maybe = await client.getOptional('/lights/unset');

// Read from local cache (no network call, returns undefined if not cached)
const cached = client.cached('/lights/brightness');
```

`set()` does not wait for an answer. If the router refuses the write, the client logs the error and keeps it for `getLastError()`; `onError` is not called. `get()` returns a `Promise` that resolves with the current value stored on the router; it answers from the cache only while a subscription without `epsilon` keeps that value current. `cached()` returns the most recent value this client has seen for the address, or `undefined` if none.

### Per-Message TTL

Pass a `ttl` option to `set()` to make values expire automatically on the router. TTL is specified in seconds.

```javascript
// Sliding TTL: expires after 60 s in which nobody read or wrote it
client.set('/lights/brightness', 0.8, { ttl: 60 });

// Absolute TTL: expires 60 s after this write, even if it is read
client.set('/lights/brightness', 0.8, { ttl: 60, absolute: true });

// Never expires
client.set('/lights/brightness', 0.8, { ttl: 0 });
```

| Option | Type | Default | Description |
|---|---|---|---|
| `ttl` | `number` | relay's default (1 hour) | Time-to-live in seconds. `0` means never expire. |
| `absolute` | `boolean` | `false` | With `ttl`: count from this write, instead of from the last read or write. |

The router removes expired params once a minute and tells nobody: subscribers get no update. See [TTL and Eviction](../core/state.md#ttl-and-eviction).

### Locks and Revisions

```javascript
client.set('/stage/spot', 0.8, { lock: true });    // only this client can write it now
client.set('/stage/spot', 0.8, { unlock: true });  // release it

client.set('/show/scene', 'act 2', { revision });  // only if nobody wrote since `revision`
```

A lock ends when its holder unlocks or disconnects. Refused writes are in `client.getLastError()`: code 401 for a lock, 400 for a revision. The current revision is in the callback's `meta`. See [State Management](../core/state.md#locks).

## Subscriptions

Subscribe to addresses or wildcard patterns. Callbacks fire whenever a matching value changes.

```javascript
// Exact address
const unsub = client.on('/lights/brightness', (value, address) => {
  console.log('Brightness changed:', value);
});

// Single-level wildcard
client.on('/sensors/*', (value, address) => {
  console.log(address, '=', value);
});

// Multi-level wildcard
client.subscribe('/sensors/**', (value, address) => {
  console.log('Deep sensor:', address, value);
});

// Unsubscribe when done
unsub();
```

`on()` and `subscribe()` are equivalent. Both return an unsubscribe function.

A client gets its own params back, but not the events, streams and gestures it sent.

For a param, the callback gets a third argument, `meta`, with `address`, `value` and the router's `revision`. A value from a snapshot also has `timestamp`, and `writer` when this client wrote it. Events and streams have no `meta`.

### Subscription Options

Throttle high-frequency updates or filter insignificant changes:

```javascript
client.on('/sensors/accelerometer', (value, address) => {
  updateUI(value);
}, {
  maxRate: 30,    // at most 30 updates per second
  epsilon: 0.01   // ignore changes smaller than 0.01
});
```

| Option | Type | Description |
|---|---|---|
| `maxRate` | `number` | Maximum updates per second |
| `epsilon` | `number` | Minimum change threshold for numeric values |

Only params and streams are thinned, and the last value always arrives. The router applies limits per connection: when several of your subscriptions match an address, it uses the least restrictive (one without limits means every update to that address is sent), and each matching callback gets the same updates.

### Resumable Subscriptions

On a relay started with `--replay-pattern`, a resumable subscription gets the logged Events it missed while disconnected. The client keeps a cursor per subscription, drops repeats, and resubscribes with the cursor after a reconnect. See [Event Replay](../core/replay.md).

```javascript
const sub = client.subscribeResumable('/chat/**', (value, address) => {
  render(address, value);
}, { after: Number(localStorage.getItem('chat-cursor') ?? 0) });

// Save it to resume in a later page load.
window.addEventListener('beforeunload', () => {
  localStorage.setItem('chat-cursor', String(sub.cursor() ?? 0));
});

sub.unsubscribe();
```

| `after` | Meaning |
|---|---|
| omitted | From now |
| `0` | Everything the relay still holds |
| a saved cursor | The events after it |

If the cursor is older than the log, the relay sends ERROR 410 (see `client.getLastError()`) and replays what it still has.

## Signal Types

CLASP defines five signal types. `set()` handles persistent state (Param signals). The other four are for transient signals.

### Events

Fire-and-forget notifications. Not stored as state, not delivered to late joiners.

```javascript
client.emit('/alerts/motion-detected', { zone: 'lobby', confidence: 0.95 });
client.emit('/cues/go');  // payload is optional
```

### Streams

High-rate continuous data. Use `stream()` when the router should treat the signal as a continuous feed rather than discrete state changes.

```javascript
// Send audio level 60 times per second
setInterval(() => {
  client.stream('/audio/level', analyser.getLevel());
}, 1000 / 60);
```

### Gestures

Phased interaction signals with a lifecycle: `start`, `move`, then `end` or `cancel`.

```javascript
// Touch/drag interaction
canvas.addEventListener('pointerdown', (e) => {
  client.gesture('/input/drag', e.pointerId, 'start', { x: e.clientX, y: e.clientY });
});

canvas.addEventListener('pointermove', (e) => {
  if (e.buttons) client.gesture('/input/drag', e.pointerId, 'move', { x: e.clientX, y: e.clientY });
});

canvas.addEventListener('pointerup', (e) => {
  client.gesture('/input/drag', e.pointerId, 'end');
});
```

The second argument is an integer id that groups the phases of one gesture; a `pointerId` is one. Subscribers get the payload's fields plus `phase` and `gestureId`. The router merges `move`s that come faster than about 60 a second; see [Gestures](../core/signals.md#gesture).

### Timelines

Keyframe automation: times are microseconds from the start, easing is `linear` (the default), `ease-in`, `ease-out`, `ease-in-out`, `step` or `cubic-bezier` (with `bezier: [x1, y1, x2, y2]`). The router delivers a timeline; it does not play it. Subscribers get it as a map value, and `timelineFrom(value)` reads it back.

```javascript
import { timelineFrom } from '@clasp-to/core';

client.timeline('/lights/brightness', [
  { time: 0, value: 0.0 },
  { time: 1_000_000, value: 1.0, easing: 'ease-out' },
  { time: 4_000_000, value: 0.0 },
], { loop: false, startTime: client.time() + 500_000 });

// The same call with the timeline as one object
client.timeline('/lights/brightness', {
  keyframes: [{ time: 0, value: 0.0 }, { time: 1_000_000, value: 1.0 }],
  loop: true,
  duration: 2_000_000,
});

client.on('/lights/brightness', (value) => {
  const timeline = timelineFrom(value); // { keyframes, loop, startTime?, duration? } or null
});
```

The options are `loop` (default `false`), `startTime` (router clock, microseconds) and `duration` (microseconds, when it is not the last keyframe's time).

## Bundles

Group sets and emits into a single message, which the router checks as a whole before it applies any of it.

```javascript
// All values arrive together
client.bundle([
  { set: ['/lights/1/brightness', 0.8] },
  { set: ['/lights/2/brightness', 0.6] },
  { emit: ['/cues/scene-change', { scene: 'Act 2' }] }
]);

// Scheduled bundle: execute at a specific server time
const twoSecondsFromNow = client.time() + 2_000_000; // microseconds
client.bundle([
  { set: ['/lights/1/brightness', 1.0] },
  { set: ['/lights/2/brightness', 1.0] }
], { at: twoSecondsFromNow });
```

`time()` returns the synchronized server time in microseconds.

## Events

Register callbacks for connection lifecycle events:

```javascript
client.onConnect(() => console.log('Connected, or connected again'));
client.onDisconnect((reason) => console.log('Disconnected:', reason));
client.onReconnect((attempt) => console.log('Trying to reconnect, attempt', attempt));
client.onError((err) => console.error('Connection error:', err.message));
```

`onReconnect` is called before each attempt, which may fail. `onConnect` is called when one works. The builder's `connect()` has already connected when you register `onConnect`, so it fires from the first reconnect on.

## Auth

Pass a token to authenticate with the router:

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('Secure Client')
  .withToken('cpsk_a1b2c3d4e5f6...')
  .connect();
```

The router validates the token during the HELLO handshake. If the token is invalid, `connect()` rejects. A token without the scope for an address connects, and the router refuses the write or subscription (`getLastError()`, code 301). See [Auth](../auth/README.md) for token generation and scope configuration.

## Browser vs Node.js

The API is the same in both. The client uses the global `WebSocket`:

| Environment | WebSocket Provider |
|---|---|
| Browser | Native `WebSocket` API |
| Node.js 22 and later | Built in |
| Older Node.js | None. Install the `ws` package and set the global |

```javascript
import { WebSocket } from 'ws';
globalThis.WebSocket ??= WebSocket;
```

Without it, `connect()` fails with `WebSocket is not defined`.

In the browser, use a CDN script tag (no build step needed):

```html
<script src="https://unpkg.com/@clasp-to/core"></script>
<script>
  const builder = new CLASP.ClaspBuilder('ws://localhost:7330')
    .withName('Browser Client');

  builder.connect().then((client) => {
    client.on('/status/*', (value, address) => {
      document.getElementById('status').textContent = address + ': ' + value;
    });
  });
</script>
```

Or as an ES module:

```html
<script type="module">
  import { ClaspBuilder } from 'https://esm.sh/@clasp-to/core@4.4.0';

  const client = await new ClaspBuilder('ws://localhost:7330')
    .withName('Browser Client')
    .connect();

  client.on('/status/*', (value, address) => {
    document.getElementById('status').textContent = `${address}: ${value}`;
  });
</script>
```

## WASM Transforms

`@clasp-to/core` does not run lenses (LensVM WASM modules). A relay built with the `lens` feature runs them on writes (`clasp-relay --lenses`), so every subscriber, this client included, gets the transformed value. The Bridge app lists a `wasm` transform type for signal routes, but such a route passes the value through unchanged.

See [WASM Transforms](../transforms/wasm-transforms.md) for details and [Authoring Lenses](../transforms/authoring-lenses.md) for writing custom modules.

## Value Types

All CLASP value types are mapped to JavaScript types:

| CLASP Type | JavaScript Type | Example |
|---|---|---|
| null | `null` | `null` |
| boolean | `boolean` | `true` |
| integer (i64) | `number` | `42` |
| float (f64) | `number` | `3.14` |
| string | `string` | `'hello'` |
| bytes | `Uint8Array` | `new Uint8Array([0x01, 0x02])` |
| array | `Array` | `[1, 'two', 3.0]` |
| object | `Object` | `{ r: 255, g: 0, b: 128 }` |

## Query

To find which params exist, subscribe to a pattern. The router answers with every match:

```javascript
client.on('/sensors/**', (value, address) => console.log(address, value));
```

`client.getSignals()` and `client.querySignals(pattern)` are something else: they list signal definitions that other clients announced, such as a unit or a range. They return an array at once and ask the router nothing, so most of the time it is empty.

## Cleanup

Close the connection when your application exits:

```javascript
client.close();
```

`disconnect()` does the same. After calling `close()`, the `connected` getter returns `false`; `onDisconnect` callbacks run once more for this close, and no other callbacks fire.

## Reconnection & Connection Lifecycle

The client reconnects by itself when `reconnect` is enabled (the default).

### Connection States

```
connecting --> connected --> disconnecting --> disconnected
                                                    |
                                                    v
                                              (auto-reconnect)
                                                    |
                                                    v
                                               connecting ...
```

### Auto-Reconnect Behavior

Auto-reconnect uses exponential backoff starting from the configured `reconnectInterval` (default: 5000ms), scaling by 1.5x per attempt up to a 30-second cap. After 10 failed attempts it stops and calls `onError`. It also stops when the router refuses the token (ERROR 300, or 302 when it has expired): `onError` gets `CLASP error 300: ...`. Get a new token and connect again.

On successful reconnect, all existing subscriptions are automatically re-established and the router sends a fresh SNAPSHOT for matched params (late-joiner sync). The first snapshot after the reconnect gives each callback the current values once, so an app that cleared what it showed when the connection dropped can draw it again. The snapshot of a new subscription that overlaps an older one does not repeat a value the older one already had at the same revision.

```javascript
const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('Resilient App')
  .withReconnect(true, 3000)   // enabled, interval in ms
  .connect();

client.onDisconnect((reason) => {
  console.log('Lost connection:', reason);
});

client.onReconnect((attempt) => {
  console.log(`Reconnect attempt #${attempt}`);
});

client.onConnect(() => {
  console.log('Connected again');
});

client.onError((err) => {
  console.error('Connection error:', err.message);
});
```

### Manual Close

Call `close()` to disconnect without triggering auto-reconnect:

```javascript
client.close(); // Disables auto-reconnect, closes WebSocket
```

## Examples

Working examples in `examples/js/`:

| File | Description |
|------|-------------|
| `simple-publisher.js` | Basic value publishing |
| `simple-subscriber.js` | Subscribe to address patterns |
| `signal-types.js` | All five signal types in action |
| `bundles-and-scheduling.js` | Atomic and scheduled bundles |
| `gestures.js` | Touch, pen, and multi-touch input |
| `video-p2p.html` | P2P video with WebRTC PeerConnection |
| `video-relay.html` | Broadcast video via CLASP relay streams |
| `late-joiner.js` | Late-joiner state synchronization |
| `locks.js` | Locks, and writing only at a known revision |
| `discovery.js` | Finding relays through a rendezvous server |
| `security-tokens.js` | CPSK token authentication |
| `embedded-server.js` | A Node.js app that publishes data and takes commands |
| `encrypted-signals.js` | E2E encrypted signals with `@clasp-to/crypto` |
| `relay-server.js` | Programmatic relay server with `@clasp-to/relay` |
| `relay-test-harness.js` | Integration test harness with ephemeral relays |
| `easy-client.js` | `@clasp-to/sdk` connect, pub/sub, rule JSON, bridge commands |
| `easy-client-devices.js` | Accounts and guests on a relay with auth |
| `easy-client-rooms.js` | Encrypted rooms, key rotation, TOFU |

## E2E Encryption

The `@clasp-to/crypto` package adds client-side AES-256-GCM encryption. The router sees addresses, but not the values sent with `CryptoClient`.

```javascript
import { CryptoClient, MemoryKeyStore } from '@clasp-to/crypto'

const crypto = new CryptoClient(client, {
  identityId: 'device-1',
  store: new MemoryKeyStore(),
})
const session = crypto.session('/myapp/signals', { passwordHash: roomSecret })
await session.start()
await session.enableEncryption()

// Encrypted. Outside the session's path these reject instead of sending plaintext
await crypto.set('/myapp/signals/fader', 0.75)
crypto.subscribe('/myapp/signals/**', (data, addr) => console.log(addr, data))
```

See [E2E Encryption](../auth/e2e-encryption.md) for the full protocol description, key exchange flow, TOFU verification, and key rotation.

## Next Steps

- [Easy Client SDK](easy-client.md): `@clasp-to/sdk` wraps `@clasp-to/core` with encrypted rooms, accounts, discovery and config builders
- [Core Concepts](../concepts/architecture.md): understand signals, state, and the router model
- [Protocol Bridges](../protocols/README.md): connect CLASP to OSC, MIDI, MQTT, and more
- [Auth & E2E Encryption](../auth/README.md): tokens, capability delegation, and E2E encryption
- [P2P & WebRTC](../core/p2p.md): direct peer-to-peer connections
- [Relay Server SDK](relay-server.md): manage relay servers from Node.js
- [Python SDK](python.md): build CLASP clients with Python
- [Rust SDK](rust.md): build CLASP clients with Rust
