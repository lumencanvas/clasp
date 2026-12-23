---
title: Bundles
description: Atomic and scheduled signal bundles
order: 4
---

# Bundles

Bundles group multiple signals into a single unit. They can be atomic (all signals delivered together) or scheduled (signals execute at a future time). Use them for updates that belong together.

## Atomic Bundles

An atomic bundle delivers multiple operations as one unit. The router checks every entry before it applies any: if one may not be written (the token's scopes, a write rule, a federation peer's namespaces), the whole bundle is refused with ERROR 403 and nothing is applied. A SET that the store refuses as it is applied (a lock held by another client, a revision mismatch) fails on its own with its usual ERROR, and the other entries still apply. This is how to change values that belong together: for example, the RGB channels of a light.

**JavaScript:**

```javascript
// Set all three color channels atomically
client.bundle([
  { set: ['/lights/room1/r', 255] },
  { set: ['/lights/room1/g', 0] },
  { set: ['/lights/room1/b', 128] },
]);
```

**Python:**

```python
# Set all three color channels atomically
await client.bundle([
    {'set': ['/lights/room1/r', 255]},
    {'set': ['/lights/room1/g', 0]},
    {'set': ['/lights/room1/b', 128]},
])
```

The router applies the entries in order as it handles the bundle, so subscribers get the three values back to back.

## Mixing Signal Types

A bundle can mix params and events. The JavaScript and Python clients take `set` and `emit` entries; streams, gestures and timelines are sent on their own.

```javascript
client.bundle([
  { set: ['/lights/stage/brightness', 1.0] },
  { set: ['/lights/stage/color', [255, 200, 100]] },
  { emit: ['/cues/go', { scene: 'finale' }] },
]);
```

This sets the stage brightness and color, then fires a cue trigger, all in one message.

## Scheduled Bundles

A scheduled bundle includes a timestamp that tells the router when to execute the operations. The timestamp is in microseconds of server time, obtained via clock synchronization. The router holds the bundle and applies it at that time, so one client can prepare a change for everyone.

**JavaScript:**

```javascript
// Execute 5 seconds from now
const future = client.time() + 5_000_000;
client.bundle([
  { set: ['/lights/stage/brightness', 1.0] },
  { emit: ['/cues/go', { scene: 'finale' }] },
], { at: future });
```

**Python:**

```python
# Execute 5 seconds from now
future = client.time() + 5_000_000
await client.bundle([
    {'set': ['/lights/stage/brightness', 1.0]},
    {'emit': ['/cues/go', {'scene': 'finale'}]},
], at=future)
```

The `client.time()` method returns the current synchronized server time in microseconds. Adding an offset gives you a future execution time. Subscribers get the result when the router applies it, plus their own network delay.

The router checks a scheduled bundle when it arrives, so one it would refuse is refused at once, and checks it again when it applies it. A timestamp that is now or past applies at once. Limits:

- At most an hour ahead of the router's clock; further is refused with ERROR 101.
- A session may have 256 bundles (about 1 MiB) waiting; past that a bundle is refused with ERROR 429.
- Waiting bundles are dropped when their session ends (a disconnect, an expired or revoked token) or the router restarts. A client that reconnects must schedule again.
- A scheduled bundle cannot be cancelled; send another for the same addresses to change the outcome.

## Bundle QoS

Bundles are labelled **Commit** (QoS 2), which does not make the router send one again if a client misses it (see [Limits](../concepts/limits.md#delivery)). A bundle travels in one frame, so it arrives whole or not at all, and:

- Its SETs are applied in order, then its PUBLISHes in order.
- Either every entry passes the router's checks (scopes, write rules, namespaces) or none is applied.
- A SET the store refuses as it is applied (a lock, a revision mismatch) fails alone; see [Atomic Bundles](#atomic-bundles).

## Wire Format

On the wire, a bundle is a single `BUNDLE` message (type code `0x30`) containing:

| Field | Type | Description |
|-------|------|-------------|
| `timestamp` | u64 or null | Scheduled execution time in microseconds (null for immediate) |
| `messages` | array | SET and PUBLISH messages; the router ignores any other type |

The entire bundle is encoded in a single frame, ensuring atomic delivery at the transport level.

## Use Cases

**Lighting scenes**: set multiple fixture properties atomically so there are no partial states:

```javascript
client.bundle([
  { set: ['/lights/spot1/brightness', 1.0] },
  { set: ['/lights/spot1/color', [255, 220, 180]] },
  { set: ['/lights/spot2/brightness', 0.5] },
  { set: ['/lights/spot2/color', [100, 100, 255]] },
  { set: ['/lights/wash/brightness', 0.3] },
]);
```

**Timed cues**: synchronize cue execution across distributed systems:

```javascript
const cueTime = client.time() + 10_000_000; // 10 seconds from now
client.bundle([
  { emit: ['/cues/go', { scene: 'act2' }] },
  { set: ['/show/state', 'act2'] },
], { at: cueTime });
```

**Related updates**: change params that belong together in one message, checked together:

```javascript
client.bundle([
  { set: ['/game/player/1/position', { x: 10, y: 20 }] },
  { set: ['/game/player/1/health', 80] },
  { set: ['/game/player/1/inventory', ['sword', 'shield']] },
]);
```

## Next Steps

- [Signal Types](./signals.md): the 5 signal types that can be included in bundles.
- [State Management](./state.md): how param state is updated within atomic bundles.
- [Addressing](./addressing.md): how bundle operations target specific addresses.
