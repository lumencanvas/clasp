---
title: Python API
description: Complete clasp-to API reference
order: 9
---

# Python API

Complete API reference for the `clasp-to` Python package. This covers the `Clasp` class, the `ClaspBuilder`, all method signatures, and type information. For usage patterns and examples, see the [Python SDK guide](../sdk/python.md).

## Installation

```bash
pip install clasp-to
```

## ClaspBuilder

The builder provides a fluent interface for constructing and connecting a `Clasp` client.

```python
from clasp import Clasp

client = await Clasp.builder("ws://localhost:7330") \
    .with_name("My App") \
    .with_features(["lighting"]) \
    .with_token("cpsk_...") \
    .with_reconnect(True) \
    .connect()
```

### Constructor

| Method                      | Returns         | Description                                       |
|-----------------------------|-----------------|---------------------------------------------------|
| `Clasp.builder(url: str)`   | `ClaspBuilder`  | Create a builder targeting the given WebSocket URL |

### Methods

| Method                                      | Returns        | Description                                     |
|---------------------------------------------|----------------|-------------------------------------------------|
| `with_name(name: str)`                      | `ClaspBuilder` | Set client name                                 |
| `with_features(features: list[str])`        | `ClaspBuilder` | Set feature tags                                |
| `with_token(token: str)`                    | `ClaspBuilder` | Set CPSK authentication token                   |
| `with_reconnect(enabled: bool, interval: float = 5.0)` | `ClaspBuilder` | Enable or disable auto-reconnect, and set `reconnect_interval` |
| `connect()`                                 | `Awaitable[Clasp]` | Connect and return a `Clasp` instance       |

## Clasp

The main client class. Can be constructed directly or via the builder.

### Constructor

```python
client = Clasp(
    url="ws://localhost:7330",
    name="CLASP Python Client",
    features=None,
    token=None,
    reconnect=True,
    reconnect_interval=5.0,
    max_reconnect_attempts=10,
)
```

| Parameter            | Type              | Default                  | Description                          |
|----------------------|-------------------|--------------------------|--------------------------------------|
| `url`                | `str`             | (required)               | WebSocket URL of the router          |
| `name`               | `str`             | `"CLASP Python Client"`  | Client name                          |
| `features`           | `list[str] \| None` | `None`                | Features listed in HELLO; `None` gives `param`, `event`, `stream`. The client always adds `notfound` and `noack` |
| `token`              | `str \| None`     | `None`                   | CPSK authentication token            |
| `reconnect`          | `bool`            | `True`                   | Whether to auto-reconnect on disconnect |
| `reconnect_interval` | `float`           | `5.0`                    | Seconds before the first reconnect attempt; each later wait is 1.5 times longer, at most 30 s |
| `max_reconnect_attempts` | `int`         | `10`                     | Failed attempts in a row before giving up (`0` = never) |

### Connection

| Member                | Type / Returns   | Description                                     |
|-----------------------|------------------|-------------------------------------------------|
| `connect()`           | `Awaitable[None]`| Connect to the router. Raises `TokenRefusedError` (a `ClaspError` with `code` 300 or 302) when the router refuses the token, `ClaspError` on other failures |
| `close()`             | `Awaitable[None]`| Disconnect and stop reconnecting                |
| `connected`           | `bool` (property)| Whether the client is currently connected       |
| `session_id`          | `str \| None` (property) | The session ID assigned by the router, `None` before connecting |
| `server`              | `ServerInfo \| None` (property) | The router's `name`, `version` and `features` from its WELCOME, `None` before connecting |

### State

| Method                                        | Returns          | Description                                             |
|-----------------------------------------------|------------------|---------------------------------------------------------|
| `set(address: str, value: Value, *, ttl: Optional[int] = None, absolute: bool = False)` | `Awaitable[None]` | Set a parameter value on the router |
| `get(address: str, timeout: float = 5.0)`     | `Awaitable[Value]`| Request the current value from the router (round-trip). An address with no value raises `NotFoundError` (a `ClaspError`) at once on a 5.0 router, or `ClaspError("Get timeout")` after `timeout` on an older one |
| `cached(address: str)`                        | `Value \| None`  | Return the locally cached value, or `None`              |

**TTL keyword arguments** for `set()`:

| Parameter  | Type   | Default | Description                                                        |
|------------|--------|---------|--------------------------------------------------------------------|
| `ttl`      | `int`  | `None`  | Time-to-live in seconds. `None` = server default, `0` = never expire. |
| `absolute` | `bool` | `False` | With `ttl`: count from this write, instead of from the last read or write. |

### Subscriptions

| Method                                                                                 | Returns      | Description                                               |
|----------------------------------------------------------------------------------------|--------------|-----------------------------------------------------------|
| `subscribe(pattern: str, callback: Callable, **opts)`                                  | `Callable`   | Subscribe to updates (params and every kind of PUBLISH) matching a glob pattern. Returns an unsubscribe callable. |
| `on(pattern: str, **opts)`                                                             | `Callable`   | Decorator form of `subscribe()`. |
| `subscribe_resumable(pattern: str, callback: Callable, after: int \| None = None)`      | `ResumableSubscription` | Subscribe with a replay cursor; see [Event Replay](../core/replay.md). `after=None` starts from now, `0` replays everything the relay holds, a saved cursor replays what came after it. |

**Callback signature**: `def callback(value: Value, address: str) -> None`, or the same as `async def`. The value comes first. An async callback runs as a task; what any callback raises goes to `on_error`. Subscriptions made before `connect()` are sent once connected.

**`ResumableSubscription`** (exported from `clasp`): `id`, `cursor()` (the log sequence of the last event delivered, or the position the relay reported when the subscription caught up; `None` before either), and `unsubscribe()`.

**Keyword options** (`**opts`):

| Option      | Type    | Description                                         |
|-------------|---------|-----------------------------------------------------|
| `max_rate` or `maxRate` | `int` | Maximum updates per second for each address |
| `epsilon`   | `float` | Minimum numeric change, sent as the SUBSCRIBE `epsilon` option |

#### Decorator Example

```python
@client.on("/events/**")
def handle_event(value, address):
    print(f"Event at {address}: {value}")
```

### Signals

| Method                                                                             | Returns | Description                                    |
|------------------------------------------------------------------------------------|---------|------------------------------------------------|
| `emit(address: str, payload: Value = None)`                                        | `Awaitable[None]`  | Emit a one-shot event signal                   |
| `stream(address: str, value: Value)`                                               | `Awaitable[None]`  | Send a continuous stream value (no state storage)|
| `gesture(address: str, gesture_id: int, phase: str, payload: Value = None)`        | `Awaitable[None]`  | Send a gesture signal with phase tracking      |
| `timeline(address: str, keyframes: list[dict], loop: bool = False, start_time: int = None, duration: int = None)` | `Awaitable[None]`  | Send keyframe automation; subscribers get it as a dict and play it |

**Gesture phases**: `"start"`, `"move"`, `"end"`, `"cancel"`

**Keyframe dict**: `{"time": int, "value": Value, "easing": str, "bezier": [x1, y1, x2, y2]}`. `time` is microseconds from the start; `easing` is `"linear"` (the default), `"ease-in"`, `"ease-out"`, `"ease-in-out"`, `"step"` or `"cubic-bezier"`; `bezier` is only for `"cubic-bezier"`. `clasp.timeline_from(value)` reads a timeline a subscriber got back into `{"keyframes", "loop", "start_time"?, "duration"?}`, or returns None; `clasp.timeline_value(...)` builds the map.

### Bundles

| Method                                                         | Returns | Description                                                |
|----------------------------------------------------------------|---------|------------------------------------------------------------|
| `bundle(messages: list[dict], at: int = None)`                 | `Awaitable[None]` | Send multiple messages atomically, optionally at server time `at` (microseconds) |

**Message dicts**: `{"set": [address, value]}` or `{"emit": [address, payload]}`. Any other entry raises `ValueError` and nothing is sent.

### Events

| Method                                        | Returns | Description                                   |
|-----------------------------------------------|---------|-----------------------------------------------|
| `on_connect(callback: Callable)`              | `None`  | Register a connection callback                |
| `on_disconnect(callback: Callable[[str \| None], None])` | `None`  | Register a disconnection callback. It is called with the reason. |
| `on_error(callback: Callable[[Exception], None])` | `None` | Register an error callback. It gets each ERROR the router sends as a `RouterError` (`code`, `address`), what a subscription callback raises, and reconnect failures. Without one, router errors are logged as warnings. |

### Time

| Method   | Returns | Description                                                |
|----------|---------|------------------------------------------------------------|
| `time()` | `int`   | Current time on the router's clock, in microseconds |

### Query

| Method                                            | Returns              | Description                                       |
|---------------------------------------------------|----------------------|---------------------------------------------------|
| `query_signals(pattern: str, timeout: float = 5.0)` | `Awaitable[list[dict]]` | Query signal definitions matching a glob pattern |
| `get_signals(pattern: str, timeout: float = 5.0)`   | `Awaitable[list[dict]]` | Alias for `query_signals`                       |

### Run

| Method  | Returns | Description                                                                      |
|---------|---------|----------------------------------------------------------------------------------|
| `run()` | `None`  | Connect, then block handling messages until the connection ends for good (`close()`, a drop with `reconnect=False`, a reconnect that gives up or is refused). Starts its own event loop; call it from plain code. |

#### Run Example

```python
from clasp import Clasp

client = Clasp("ws://localhost:7330", name="Sensor Reader")

@client.on("/sensors/**")
def on_sensor(value, address):
    print(f"{address} = {value}")

client.run()  # connects, then blocks until the connection ends
```

## Types

### Value

The Python `Value` type maps to native Python types:

| CLASP Type | Python Type  | Example              |
|------------|--------------|----------------------|
| Null       | `None`       | `None`               |
| Boolean    | `bool`       | `True`               |
| Integer    | `int`        | `42`                 |
| Float      | `float`      | `3.14`               |
| String     | `str`        | `"hello"`            |
| Blob       | `bytes`      | `b"\x00\xff"`        |
| Array      | `list`       | `[1, 2, 3]`          |
| Map        | `dict`       | `{"key": "value"}`   |

### Signal Definition Dict

Returned by `query_signals()` and `get_signals()`:

```python
{
    "address": "/path/to/signal",
    "type": "param",        # "param", "event", "stream", "gesture", "timeline"
    "datatype": "f32",      # or None
    "access": "rw",         # or None
}
```

## Next Steps

- [Python SDK guide](../sdk/python.md): usage patterns and getting started
- [JavaScript API](js-api.md): JavaScript/TypeScript client reference
- [Rust Crates](rust-crates.md): Rust crate reference
