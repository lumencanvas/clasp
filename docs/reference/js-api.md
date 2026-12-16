---
title: JavaScript API
description: Complete @clasp-to/core API reference
order: 8
---

# JavaScript API

Complete API reference for the `@clasp-to/core` package (v4.1.0+). This covers the `ClaspBuilder` and `Clasp` classes, all method signatures, and type definitions. For usage patterns and examples, see the [JavaScript SDK guide](../sdk/javascript.md).

## Installation

```bash
npm install @clasp-to/core
```

## ClaspBuilder

The builder is the primary way to create a connected `Clasp` instance.

```typescript
import { Clasp } from '@clasp-to/core';

const client = await Clasp.builder("ws://localhost:7330")
  .withName("My App")
  .withFeatures(["lighting"])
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
| `features(features: string[])`              | `ClaspBuilder` | Set feature tags (alias: `withFeatures`)             |
| `withFeatures(features: string[])`          | `ClaspBuilder` | Set feature tags                                     |
| `token(token: string)`                      | `ClaspBuilder` | Set CPSK authentication token (alias: `withToken`)   |
| `withToken(token: string)`                  | `ClaspBuilder` | Set CPSK authentication token                        |
| `reconnect(enabled: boolean)`               | `ClaspBuilder` | Enable or disable auto-reconnect (alias: `withReconnect`) |
| `withReconnect(enabled: boolean)`           | `ClaspBuilder` | Enable or disable auto-reconnect                     |
| `reconnectInterval(ms: number)`             | `ClaspBuilder` | Set reconnect delay in milliseconds (default: 5000)  |
| `connect()`                                 | `Promise<Clasp>` | Connect to the router and return a `Clasp` instance |

## Clasp

The main client class. All state operations, subscriptions, and signal methods are available on this object.

### Connection

| Member                        | Type / Returns     | Description                                     |
|-------------------------------|--------------------|-------------------------------------------------|
| `connect()`                   | `Promise<void>`    | Manually (re)connect to the router              |
| `close()`                     | `void`             | Disconnect and release resources                |
| `connected`                   | `boolean` (getter) | Whether the client is currently connected       |
| `session`                     | `string` (getter)  | The current session ID assigned by the router   |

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
| `ttl`      | `number`  | `0`     | Time-to-live in seconds. `0` means never expire.                   |
| `absolute` | `boolean` | `false` | When `true`, TTL counts from the first set and is not reset by subsequent writes. |

### Subscriptions

| Method                                                          | Returns    | Description                                         |
|-----------------------------------------------------------------|------------|-----------------------------------------------------|
| `subscribe(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions)` | `() => void` | Subscribe to updates (params and events) matching a glob pattern. Returns an unsubscribe function. |
| `on(pattern: string, callback: SubscriptionCallback, options?: SubscribeOptions)` | `() => void` | Shorthand for `subscribe()`. |
| `subscribeResumable(pattern: string, callback: SubscriptionCallback, options?: { after?: number })` | `{ id: number; cursor(): number \| null; unsubscribe(): void }` | Subscribe with a replay cursor; see [Event Replay](../core/replay.md). `after` omitted starts from now, `0` replays everything the relay holds, a saved cursor replays what came after it. |

**SubscriptionCallback**: `(value: Value, address: string, meta?: ParamValue) => void`. The value comes first. `meta` (address, value, revision, writer, timestamp) is passed only for params delivered in a snapshot. A snapshot value the client already holds at the same revision goes only to subscriptions that have not had it, so a callback is not called twice for one value by the snapshot after connecting and the one its SUBSCRIBE gets.

The object `subscribeResumable()` returns has no exported type name. `cursor()` is the log sequence of the last event delivered, or the position the relay reported when the subscription caught up; `null` before either. Save it and pass it as `after` to resume in a later run.

### SubscribeOptions

| Field      | Type     | Default | Description                                            |
|------------|----------|---------|--------------------------------------------------------|
| `maxRate`  | `number` | --      | Maximum updates per second (client-side throttle)      |
| `epsilon`  | `number` | --      | Minimum change in numeric value to trigger the callback|

### Signals

| Method                                                                          | Returns | Description                                    |
|---------------------------------------------------------------------------------|---------|------------------------------------------------|
| `emit(address: string, payload?: Value)`                                        | `void`  | Emit a one-shot event signal                   |
| `stream(address: string, value: Value)`                                         | `void`  | Send a continuous stream value (no state storage)|
| `gesture(address: string, id: string, phase: GesturePhase, payload?: Value)`    | `void`  | Send a gesture signal with phase tracking      |
| `timeline(address: string, keyframes: TimelineKeyframe[], options?: TimelineOptions)` | `void`  | Send keyframe automation; subscribers get it as a map and play it |

### Bundles

| Method                                                    | Returns | Description                                              |
|-----------------------------------------------------------|---------|----------------------------------------------------------|
| `bundle(messages: BundleMessage[], options?: BundleOptions)` | `void`  | Send multiple messages atomically, optionally scheduled  |

**BundleOptions**: `{ at?: number }`, an optional timestamp for scheduled delivery.

### Events

| Method                                | Returns    | Description                                      |
|---------------------------------------|------------|--------------------------------------------------|
| `onConnect(callback: () => void)`     | `void` | Register a connection callback. |
| `onDisconnect(callback: (reason?: string) => void)`  | `void` | Register a disconnection callback. |
| `onError(callback: (error: Error) => void)` | `void` | Register an error callback. |
| `onReconnect(callback: (attempt: number) => void)`   | `void` | Register a callback called on each reconnection attempt, with the attempt number. |

### Time

| Method   | Returns  | Description                                              |
|----------|----------|----------------------------------------------------------|
| `time()` | `number` | Current synchronized time in seconds from the router clock|

### Query

| Method                              | Returns                    | Description                                      |
|-------------------------------------|----------------------------|--------------------------------------------------|
| `getSignals()`                      | `Promise<SignalDefinition[]>` | Retrieve all signal definitions from the router |
| `querySignals(pattern: string)`     | `Promise<SignalDefinition[]>` | Query signal definitions matching a glob pattern|

### Error

| Method            | Returns            | Description                                  |
|-------------------|--------------------|----------------------------------------------|
| `getLastError()`  | `Error \| null`    | Return the most recent error, or `null`      |
| `clearError()`    | `void`             | Clear the stored error                       |

## Types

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
enum SignalType {
  Param = "param",
  Event = "event",
  Stream = "stream",
  Gesture = "gesture",
}
```

### GesturePhase

```typescript
enum GesturePhase {
  Begin = "begin",
  Update = "update",
  End = "end",
}
```


### SignalDefinition

```typescript
interface SignalDefinition {
  address: string;
  type: SignalType;
  value: Value;
  meta: SignalMeta;
}
```

### SignalMeta

```typescript
interface SignalMeta {
  timestamp: number;
  source: string;
  sequence: number;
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

### BundleMessage

```typescript
interface BundleMessage {
  address: string;
  value: Value;
}
```

## Next Steps

- [JavaScript SDK guide](../sdk/javascript.md): usage patterns and getting started
- [Python API](python-api.md): Python client reference
- [Rust Crates](rust-crates.md): Rust crate reference
