---
title: JavaScript API
description: Complete @clasp-to/core API reference
order: 8
---

# JavaScript API

Complete API reference for the `@clasp-to/core` package (as of CLASP 5.0). This covers the `ClaspBuilder` and `Clasp` classes, all method signatures, and type definitions. For usage patterns and examples, see the [JavaScript SDK guide](../sdk/javascript.md).

## Installation

```bash
npm install @clasp-to/core
```

Needs a browser or Node.js 22 or later; see [WebSocket in Node.js](../sdk/javascript.md#browser-vs-nodejs) for older versions.

## ClaspBuilder

The builder is the primary way to create a connected `Clasp` instance.

```typescript
import { Clasp } from '@clasp-to/core';

const client = await Clasp.builder("ws://localhost:7330")
  .withName("My App")
  .withToken("cpsk_...")
  .withReconnect(true)
  .connect();
```

### Constructor

| Method                       | Returns        | Description                            |
|------------------------------|----------------|----------------------------------------|
| `Clasp.builder(url: string)` | `ClaspBuilder` | Create a builder targeting the given WebSocket URL |

### Methods

| Method                                      | Returns        | Description                                          |
|---------------------------------------------|----------------|------------------------------------------------------|
| `name(name: string)`                        | `ClaspBuilder` | Set client name (alias: `withName`)                  |
| `withName(name: string)`                    | `ClaspBuilder` | Set client name                                      |
| `features(features: string[])`              | `ClaspBuilder` | Set the features to list in HELLO; the default is `param`, `event`, `stream`, and the client always adds `notfound` and `noack` (alias: `withFeatures`) |
| `withFeatures(features: string[])`          | `ClaspBuilder` | As `features`                                     |
| `token(token: string)`                      | `ClaspBuilder` | Set the authentication token (alias: `withToken`)   |
| `withToken(token: string)`                  | `ClaspBuilder` | Set the authentication token                       |
| `reconnect(enabled: boolean)`               | `ClaspBuilder` | Enable or disable auto-reconnect (alias: `withReconnect`) |
| `withReconnect(enabled: boolean, intervalMs?: number)` | `ClaspBuilder` | Enable or disable auto-reconnect, and set its delay |
| `reconnectInterval(ms: number)`             | `ClaspBuilder` | Set reconnect delay in milliseconds (default: 5000)  |
| `connect()`                                 | `Promise<Clasp>` | Connect to the router and return a `Clasp` instance |

## Clasp

The main client class. All state operations, subscriptions, and signal methods are available on this object.

### Connection

| Member                        | Type / Returns     | Description                                     |
|-------------------------------|--------------------|-------------------------------------------------|
| `connect(timeout?: number)`   | `Promise<void>`    | Manually (re)connect to the router; rejects after `timeout` ms (default 10000) |
| `close()`                     | `void`             | Disconnect and release resources                |
| `disconnect()`                | `void`             | The same as `close()`                           |
| `connected`                   | `boolean` (getter) | Whether the client is currently connected       |
| `session`                     | `string \| null` (getter) | The session ID the router assigned, `null` before connecting |
| `server`                      | `ServerInfo \| null` (getter) | The router's `{ name, version, features }` from its WELCOME |

### State

| Method                             | Returns           | Description                                              |
|------------------------------------|-------------------|----------------------------------------------------------|
| `set(address: string, value: Value, options?: SetOptions)` | `void`          | Set a parameter value on the router                      |
| `get(address: string)`             | `Promise<Value>`  | Request the current value from the router (round-trip). An address with no value rejects at once with "No value at ..." on a 5.0 router, or with "Timeout" after 5 s on an older one |
| `getOptional(address: string)`     | `Promise<Value \| undefined>` | As `get`, but resolves `undefined` when the router says the address has no value |
| `cached(address: string)`         | `Value \| undefined` | Return the locally cached value, or `undefined` if not yet received |

### SetOptions

| Field      | Type      | Default | Description                                                        |
|------------|-----------|---------|--------------------------------------------------------------------|
| `ttl`      | `number`  | relay's default (1 hour) | Time-to-live in seconds. `0` means never expire. |
| `absolute` | `boolean` | `false` | With `ttl`: count from this write, instead of from the last read or write. |
| `lock`     | `boolean` | `false` | Take the lock: only this client can write the address until it unlocks or disconnects. |
| `unlock`   | `boolean` | `false` | Release the lock with this write. |
| `revision` | `number`  | none    | Write only if the param is still at this revision. |

`set()` does not wait for an answer and does not throw when the router refuses. The client logs the router's error and keeps it for `getLastError()`: code 401 for a param somebody else has locked, 400 for a revision that is no longer current, 301 for a token without the scope. `onError` is not called. See [State](../core/state.md#locks) for locks and revisions, and [`locks.js`](https://github.com/lumencanvas/clasp/blob/main/examples/js/locks.js) for a working example.

Expired params are removed once a minute, and subscribers are not told.

### Subscriptions

| Method                                                          | Returns    | Description                                         |
|-----------------------------------------------------------------|------------|-----------------------------------------------------|
| `subscribe(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions)` | `() => void` | Subscribe to updates (params and every kind of PUBLISH) matching a glob pattern. Returns an unsubscribe function. |
| `on(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions)` | `() => void` | Shorthand for `subscribe()`. |
| `subscribeResumable(pattern: string, callback: SubscriptionCallback, options?: { after?: number })` | `{ id: number; cursor(): number \| null; unsubscribe(): void }` | Subscribe with a replay cursor; see [Event Replay](../core/replay.md). `after` omitted starts from now, `0` replays everything the relay holds, a saved cursor replays what came after it. |

**SubscriptionCallback**: `(value: Value, address: string, meta?: ParamValue) => void`. The value comes first. `meta` (address, value, revision, writer, timestamp) is passed for params: from a snapshot, and for live changes from a 5.0 router. `timestamp` comes only with a snapshot, and `writer` only when this client wrote the value. Events and streams have no `meta`. A snapshot value the client already holds at the same revision goes only to subscriptions that have not had it, so a callback is not called twice for one value by the snapshot after connecting and the one its SUBSCRIBE gets. After a reconnect, the first snapshot that holds a value gives it to every matching callback once more, so an app that cleared its view when the connection dropped can redraw it.

The object `subscribeResumable()` returns has no exported type name. `cursor()` is the log sequence of the last event delivered, or the position the relay reported when the subscription caught up; `null` before either. Save it and pass it as `after` to resume in a later run.

### SubscribeOptions

| Field      | Type     | Default | Description                                            |
|------------|----------|---------|--------------------------------------------------------|
| `maxRate`  | `number` | none    | Maximum updates per second, applied by the router       |
| `epsilon`  | `number` | none    | Minimum change in a numeric value, applied by the router|

### Signals

| Method                                                                          | Returns | Description                                    |
|---------------------------------------------------------------------------------|---------|------------------------------------------------|
| `emit(address: string, payload?: Value)`                                        | `void`  | Emit a one-shot event signal                   |
| `stream(address: string, value: Value)`                                         | `void`  | Send a continuous stream value (no state storage)|
| `gesture(address: string, id: number, phase: GesturePhase, payload?: Value)`    | `void`  | Send touch or pen input. `id` is an integer that ties the phases of one gesture together. Subscribers get the payload's fields plus `phase` and `gestureId`. Also takes one object, `gesture(address, { id, phase, ...payload })` |
| `timeline(address: string, keyframes: TimelineKeyframe[], options?: TimelineOptions)` | `void`  | Send keyframe automation; subscribers get it as a map and play it |
| `timeline(address: string, timeline: Partial<Timeline>)` | `void`  | The same, with keyframes and options in one object (`{ keyframes, loop, startTime, duration }`) |

### Bundles

| Method                                                    | Returns | Description                                              |
|-----------------------------------------------------------|---------|----------------------------------------------------------|
| `bundle(messages: BundleEntry[], options?: BundleOptions)` | `void`  | Send multiple messages atomically, optionally scheduled  |

**BundleOptions**: `{ at?: number }`, when the router should apply it, in microseconds on its clock (`client.time()`).

### Events

| Method                                | Returns    | Description                                      |
|---------------------------------------|------------|--------------------------------------------------|
| `onConnect(callback: () => void)`     | `void` | Called after each successful connection, reconnects included. |
| `onDisconnect(callback: (reason?: string) => void)`  | `void` | Register a disconnection callback. |
| `onError(callback: (error: Error) => void)` | `void` | Called for connection errors, a token the router refuses (`CLASP error 300: ...`), an exception thrown by a subscription callback, and when the client gives up reconnecting (after 10 attempts). Not called when the router refuses a message: see `getLastError()`. |
| `onReconnect(callback: (attempt: number) => void)`   | `void` | Called before each reconnection attempt, with its number. The attempt may fail; `onConnect` tells you it worked. |

### Time

| Method   | Returns  | Description                                              |
|----------|----------|----------------------------------------------------------|
| `time()` | `number` | Current time on the router's clock, in microseconds |

### Query

| Method                              | Returns                    | Description                                      |
|-------------------------------------|----------------------------|--------------------------------------------------|
| `getSignals()`                      | `SignalDefinition[]` | Signals announced to this client since it connected |
| `querySignals(pattern: string)`     | `SignalDefinition[]` | The announced signals whose address matches a pattern |

Both return at once, from what other clients announced (ANNOUNCE); they ask the router nothing. A param nobody announced is not listed. To find what params exist, subscribe to a pattern: the snapshot holds every match.

### Error

| Method            | Returns            | Description                                  |
|-------------------|--------------------|----------------------------------------------|
| `getLastError()`  | `ErrorMessage \| null` | The last error the router sent: `{ code, message, address? }`, or `null` |
| `clearError()`    | `void`             | Clear the stored error                       |

## Types

`SetOptions`, `BundleOptions`, `TimelineOptions`, `GesturePhase` and the bundle entry below name the shapes of method parameters; the package does not export types by those names. The other types here are exported.

### Value

The `Value` type represents any CLASP-compatible value:

```typescript
type Value =
  | null
  | boolean
  | number
  | string
  | Uint8Array
  | Value[]
  | { [key: string]: Value };
```

### SignalType

```typescript
type SignalType = 'param' | 'event' | 'stream' | 'gesture' | 'timeline';
```

### GesturePhase

```typescript
type GesturePhase = 'start' | 'move' | 'end' | 'cancel';
```


### SignalDefinition

```typescript
interface SignalDefinition {
  address: string;
  type: SignalType;
  datatype?: string;
  access?: string;
  meta?: {
    unit?: string;
    range?: [number, number];
    default?: Value;
    description?: string;
  };
}
```

### TimelineKeyframe

```typescript
interface TimelineKeyframe {
  time: number; // microseconds from the start
  value: Value;
  easing?: 'linear' | 'ease-in' | 'ease-out' | 'ease-in-out' | 'step' | 'cubic-bezier'; // default linear
  bezier?: [number, number, number, number]; // for 'cubic-bezier'
}
```

### TimelineOptions

```typescript
interface TimelineOptions {
  loop?: boolean;
  startTime?: number; // router clock (client.time()), microseconds
  duration?: number; // microseconds, if not the last keyframe's time
}
```

A subscriber gets the timeline as a map value. `timelineFrom(value)` returns `{ keyframes, loop, startTime?, duration? }`, or null for a value that is not a timeline; `timelineValue(timeline)` builds the map.

### Bundle entry

Each entry of `bundle()`. The exported `BundleMessage` type is the BUNDLE wire message, not this.

```typescript
interface BundleEntry {
  set?: [address: string, value: Value];
  emit?: [address: string, payload: Value];
}
```

## Next Steps

- [JavaScript SDK guide](../sdk/javascript.md): usage patterns and getting started
- [Python API](python-api.md): Python client reference
- [Rust Crates](rust-crates.md): Rust crate reference
