---
title: Python SDK
description: Build CLASP clients with Python
order: 2
---

# Python SDK

The `clasp-to` package provides an async WebSocket client for connecting to a CLASP router from Python 3.8+. It supports the builder pattern, decorator-based subscriptions, all five signal types, and automatic reconnection.

## Installation

```bash
pip install clasp-to
```

## Connecting

### Builder Pattern

```python
from clasp import Clasp

client = await Clasp.builder('ws://localhost:7330') \
    .with_name('Sensor Hub') \
    .with_reconnect(True) \
    .with_features(['param', 'event', 'stream']) \
    .connect()

print('Connected, session:', client.session_id)
```

### Direct Constructor

```python
from clasp import Clasp

client = Clasp(
    'ws://localhost:7330',
    name='Sensor Hub',
    features=['param', 'event', 'stream'],
    reconnect=True,
    reconnect_interval=5.0
)
await client.connect()
```

| Builder Method | Constructor Param | Description |
|---|---|---|
| `.with_name(name)` | `name` | Client display name (default: `'CLASP Python Client'`) |
| `.with_token(token)` | `token` | CPSK auth token |
| `.with_reconnect(bool, interval)` | `reconnect`, `reconnect_interval` | Enable auto-reconnect (default: `True`, first wait 5.0 s) |
| | `max_reconnect_attempts` | Failed attempts in a row before giving up (default 10, 0 = never) |
| `.with_features(list)` | `features` | Signal types the client handles: `param`, `event`, `stream`, `gesture`, `timeline` (default: the first three). Other names are ignored |

`connect()` returns a `Clasp` instance (builder) or `None` (direct), and resolves once the WebSocket handshake and CLASP HELLO exchange complete.

`client.server` holds what the router said about itself in its WELCOME, a `ServerInfo` with `name`, `version` and `features`, or `None` before the first connection. A router with an event log lists `resume` (resumable subscriptions get what they missed); a 5.0 router lists `getid`. It is updated on each reconnect.

## Setting and Getting State

`set()`, `get()`, `emit()`, `stream()`, `gesture()`, `timeline()` and `bundle()` are coroutines: without `await` nothing is sent.

State is the primary data model in CLASP. Values set at an address persist on the router and are delivered to late joiners.

```python
# Write state
await client.set('/lights/brightness', 0.8)
await client.set('/lights/color', {'r': 255, 'g': 100, 'b': 0})

# Read state: asks the router unless a subscription keeps the cached value
# current (5 s default timeout)
brightness = await client.get('/lights/brightness')
print(brightness)  # 0.8

# Read state with custom timeout
color = await client.get('/lights/color', timeout=10.0)

# Nothing set there: against a 5.0 router get() raises NotFoundError (a
# ClaspError) at once; an older one does not answer, and get() times out.
from clasp import NotFoundError
try:
    await client.get('/lights/unset')
except NotFoundError:
    pass

# Read from local cache (no network call, returns None if not cached)
cached = client.cached('/lights/brightness')
```

### Per-Message TTL

Pass `ttl` and `absolute` keyword arguments to `set()` to make values expire automatically on the router. TTL is specified in seconds.

```python
# Sliding TTL: resets countdown on every new set() to the same address
await client.set('/lights/brightness', 0.8, ttl=60)

# Absolute TTL: expires 60s after the first set(), ignoring later updates
await client.set('/lights/brightness', 0.8, ttl=60, absolute=True)

# Never expire, whatever the router's default
await client.set('/lights/brightness', 0.8, ttl=0)
```

| Option | Type | Default | Description |
|---|---|---|---|
| `ttl` | `int` | `None` | Time-to-live in seconds. `0` means never expire; without it the router's default applies. |
| `absolute` | `bool` | `False` | When `True`, TTL counts from the first set and is not reset by subsequent writes. |

## Subscriptions

Subscribe to addresses or wildcard patterns. CLASP Python supports both a decorator pattern and a function-call pattern. A callback is called with `(value, address)` for every signal type: params, events, streams, gestures and timelines. It can be a plain function or an `async def`; an async callback runs as a task, so a slow one does not hold up other messages. What a callback raises goes to `on_error`.

You can subscribe before `connect()`: the subscriptions are sent once the client is connected, and again after each reconnect.

### Decorator Pattern

```python
@client.on('/sensors/*')
def on_sensor(value, address):
    print(f'{address}: {value}')

@client.on('/sensors/temperature', max_rate=10, epsilon=0.1)
async def on_temp(value, address):
    await update_display(value)
```

### Function Pattern

```python
def handle_brightness(value, address):
    print(f'Brightness: {value}')

unsub = client.subscribe('/lights/brightness', handle_brightness)

# Unsubscribe when done
unsub()
```

### Wildcard Patterns

| Pattern | Matches | Example Match |
|---|---|---|
| `/sensors/temperature` | Exact address | `/sensors/temperature` |
| `/sensors/*` | Any single level under `/sensors/` | `/sensors/humidity` |
| `/sensors/**` | Any depth under `/sensors/` | `/sensors/room/1/temp` |

### Subscription Options

Pass options as keyword arguments to throttle or filter updates:

| Option | Type | Description |
|---|---|---|
| `max_rate` (or `maxRate`) | `int` | Maximum updates per second for each address |
| `epsilon` | `float` | Minimum change threshold for numeric values |

### Resumable Subscriptions

On a relay started with `--replay-pattern`, a resumable subscription gets the logged Events it missed while disconnected. The client keeps a cursor per subscription, drops repeats, and resubscribes with the cursor after a reconnect. See [Event Replay](../core/replay.md).

```python
# after=None: from now. after=0: everything the relay holds. A saved cursor: after it.
sub = client.subscribe_resumable("/chat/**", on_message, after=saved_cursor)

# Save it to resume in a later run.
saved_cursor = sub.cursor()
sub.unsubscribe()
```

## Signal Types

CLASP defines five signal types. `set()` handles persistent state (Param signals). The other four are for transient signals.

### Events

Fire-and-forget notifications. Not stored as state, not delivered to late joiners.

```python
await client.emit('/alerts/motion-detected', {'zone': 'lobby', 'confidence': 0.95})
await client.emit('/cues/go')  # payload is optional
```

### Streams

High-rate continuous data.

```python
import asyncio

while True:
    level = read_audio_level()
    await client.stream('/audio/level', level)
    await asyncio.sleep(1 / 60)
```

### Gestures

Phased interaction signals with a lifecycle: `start`, `move`, then `end` or `cancel`. The second argument is an integer id that ties the phases of one gesture together, such as a finger or a pointer.

```python
# Start a gesture
await client.gesture('/input/fader', 1, 'start', {'value': 0.0})

# Update as the user drags
await client.gesture('/input/fader', 1, 'move', {'value': 0.5})

# End the gesture
await client.gesture('/input/fader', 1, 'end')
```

Any other phase name is sent as `start`.

### Timelines

Keyframe automation: times are microseconds from the start, easing is `linear` (the default), `ease-in`, `ease-out`, `ease-in-out`, `step` or `cubic-bezier` (with `bezier: [x1, y1, x2, y2]`). The router delivers a timeline; it does not play it. Subscribers get it as a dict value, and `timeline_from(value)` reads it back.

```python
from clasp import timeline_from

await client.timeline('/lights/brightness', [
    {'time': 0, 'value': 0.0},
    {'time': 1_000_000, 'value': 1.0, 'easing': 'ease-out'},
    {'time': 4_000_000, 'value': 0.0},
], loop=False, start_time=client.time() + 500_000)

@client.on('/lights/brightness')
def on_timeline(value, address):
    timeline = timeline_from(value)  # {'keyframes', 'loop', 'start_time'?, 'duration'?} or None
```

## Bundles

Group multiple operations into a single message. Bundles are delivered atomically.

```python
# Atomic bundle
await client.bundle([
    {'set': ['/lights/1/brightness', 0.8]},
    {'set': ['/lights/2/brightness', 0.6]},
    {'emit': ['/cues/scene-change', {'scene': 'Act 2'}]}
])

# Scheduled bundle: execute at a specific server time
two_seconds = client.time() + 2_000_000  # microseconds
await client.bundle([
    {'set': ['/lights/1/brightness', 1.0]},
    {'set': ['/lights/2/brightness', 1.0]}
], at=two_seconds)
```

`time()` returns the synchronized server time in microseconds as an integer. An entry that is neither `{'set': [address, value]}` nor `{'emit': [address, payload]}` raises `ValueError`, and nothing is sent.

## Events

Register callbacks for connection lifecycle events:

```python
@client.on_connect
def connected():
    print('Connected')

@client.on_disconnect
def disconnected(reason):
    print(f'Disconnected: {reason}')

@client.on_error
def error(err):
    print(f'Error: {err}')
```

`on_error` gets each ERROR the router sends as a `RouterError` (a `ClaspError` with `code` and `address`): a write the token may not make (301), a lock held by another client (401), a rate limit (429). `set()`, `emit()` and the other sends do not wait for an answer, so a refused write shows up here. Without an `on_error` callback these errors go to the `clasp.client` logger as warnings.

## Running

For a script, `run()` connects and then handles messages until the connection ends for good: `close()` from a callback, a drop with `reconnect=False`, or a reconnect that gives up or has its token refused. It reconnects as usual in between. It starts its own event loop, so call it from plain code, not from inside `asyncio`:

```python
from clasp import Clasp

client = Clasp('ws://localhost:7330', name='Worker')

@client.on('/tasks/*')
def on_task(value, address):
    print(f'Task: {address} = {value}')

client.run()  # blocks until the connection ends for good
```

For integration with existing async code, use `asyncio` directly:

```python
import asyncio
from clasp import Clasp

async def main():
    client = await Clasp.builder('ws://localhost:7330') \
        .with_name('Async Worker') \
        .connect()

    @client.on('/tasks/*')
    def on_task(value, address):
        print(f'Task: {address} = {value}')

    await asyncio.Event().wait()  # run forever

asyncio.run(main())
```

## Auth

Pass a CPSK token to authenticate with the router:

```python
client = await Clasp.builder('ws://localhost:7330') \
    .with_name('Secure Client') \
    .with_token('cpsk_a1b2c3d4e5f6...') \
    .connect()
```

Or via the direct constructor:

```python
client = Clasp('ws://localhost:7330', token='cpsk_a1b2c3d4e5f6...')
await client.connect()
```

The router validates the token during the HELLO handshake. If it refuses the token, `connect()` raises `TokenRefusedError`. A token that is accepted but lacks a scope gets an ERROR for each refused operation, which goes to `on_error`. See [Auth](../auth/README.md) for token generation and scope configuration.

## Value Types

CLASP value types map to Python types:

| CLASP Type | Python Type | Example |
|---|---|---|
| null | `None` | `None` |
| boolean | `bool` | `True` |
| integer (i64) | `int` | `42` |
| float (f64) | `float` | `3.14` |
| string | `str` | `'hello'` |
| bytes | `bytes` | `b'\x01\x02'` |
| array | `list` | `[1, 'two', 3.0]` |
| object | `dict` | `{'r': 255, 'g': 0, 'b': 128}` |

## Query

List the signals that clients have announced to the router (with ANNOUNCE), as their definitions:

```python
# Announced signals matching a pattern (5s default timeout)
sensors = await client.query_signals('/sensors/**')

# With custom timeout
all_signals = await client.get_signals('/sensors/**', timeout=10.0)
```

This does not list params that were only `set()`, and the Python client has no method to announce signals, so the list is empty unless another client announces some. To read the current values under a pattern, subscribe to it: the router answers with a snapshot.

## Cleanup

Close the connection when your application exits:

```python
await client.close()
```

After calling `close()`, the `connected` property returns `False` and no further callbacks fire.

## Reconnection & Connection Lifecycle

The Python client manages reconnection automatically when `reconnect=True` (the default).

### Auto-Reconnect Behavior

When the WebSocket drops, the client tries to connect again. Before each attempt it waits `reconnect_interval` (default 5.0 s) times 1.5 to the power of the attempts made so far, at most 30 s. It gives up after `max_reconnect_attempts` failures in a row (default 10, 0 for no limit) and reports `Max reconnect attempts (10) reached` to `on_error`. On a successful reconnect, all subscriptions are re-established (resumable ones with their cursor), the router sends a fresh SNAPSHOT, whose values reach the callbacks once again, and `on_connect` callbacks run again.

If the router refuses the token (ERROR 300, or 302 when it has expired), the client stops at once: `connect()` raises `TokenRefusedError` (a `ClaspError` with the `code`), and during a reconnect the same error goes to `on_error`. Get a new token and connect again. A 5.0 router also closes a session when its token expires or is revoked, so a long-lived client ends up here when its token runs out.

```python
client = Clasp(
    'ws://localhost:7330',
    name='Resilient App',
    reconnect=True,
    reconnect_interval=3.0,
    max_reconnect_attempts=0,  # keep trying
)

@client.on_connect
def connected():
    print('Connected (or reconnected)')

@client.on_disconnect
def disconnected(reason):
    print(f'Lost connection ({reason}), reconnecting...')

@client.on_error
def error(err):
    print(f'Error: {err}')

await client.connect()
```

### Manual Close

Call `close()` to disconnect without triggering auto-reconnect:

```python
await client.close()
```

## Examples

Working examples in `examples/python/`:

| File | Description |
|------|-------------|
| `signal_types.py` | All five signal types in action |
| `bundles_and_scheduling.py` | Atomic and scheduled bundles |
| `late_joiner.py` | Late-joiner state synchronization |
| `security_tokens.py` | CPSK token authentication |
| `embedded_server.py` | A Python app that publishes data and takes commands (there is no Python router) |

## Next Steps

- [Core Concepts](../concepts/architecture.md): understand signals, state, and the router model
- [Protocol Bridges](../protocols/README.md): connect CLASP to OSC, MIDI, MQTT, and more
- [Auth](../auth/README.md): CPSK tokens and capability delegation
- [P2P & WebRTC](../core/p2p.md): direct peer-to-peer connections
- [JavaScript SDK](javascript.md): build CLASP clients with JavaScript
- [Rust SDK](rust.md): build CLASP clients with Rust
