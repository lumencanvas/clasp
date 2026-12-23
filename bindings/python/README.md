# CLASP Python Client

A Python client for CLASP (Creative Low-Latency Application Streaming Protocol), for creative tools communication. Python 3.8 or later.

## Installation

```bash
pip install clasp-to
```

## Quick Start

```python
import asyncio
from clasp import Clasp

async def main():
    # Connect to a CLASP server
    sf = Clasp('ws://localhost:7330')
    await sf.connect()

    # Subscribe to parameter changes
    @sf.on('/lumen/layer/*/opacity')
    def on_opacity(value, address):
        print(f'{address} = {value}')

    # Set a parameter
    await sf.set('/lumen/layer/0/opacity', 0.75)

    # Get a parameter
    opacity = await sf.get('/lumen/layer/0/opacity')
    print(f'Current opacity: {opacity}')

    # Emit an event
    await sf.emit('/lumen/cue/fire', {'cue': 1})

    # Keep running
    await asyncio.Event().wait()

asyncio.run(main())
```

In a plain script without `asyncio`, `run()` connects and blocks instead. It starts its own event loop, so it raises `RuntimeError` inside `async` code:

```python
from clasp import Clasp

sf = Clasp('ws://localhost:7330')

@sf.on('/lumen/layer/*/opacity')
def on_opacity(value, address):
    print(f'{address} = {value}')

sf.run()
```

## Builder Pattern

```python
from clasp import ClaspBuilder

async def main():
    client = await (
        ClaspBuilder('ws://localhost:7330')
        .with_name('My Python App')
        .with_features(['param', 'event'])
        .with_reconnect(True, interval=5.0)
        .connect()
    )

    # Use client...
    await client.close()
```

## API Reference

### Clasp

`connect`, `close`, `set`, `get`, `emit`, `stream`, `gesture`, `timeline`, `bundle` and `query_signals` are coroutines: `await` them.

- `connect()`: connect to the router. A refused token raises `TokenRefusedError`
- `close()`: close the connection
- `subscribe(pattern, callback, **options)`: subscribe to an address pattern, with the options `max_rate` (or `maxRate`) and `epsilon`; returns an unsubscribe function
- `on(pattern, **options)`: decorator for subscriptions
- `subscribe_resumable(pattern, callback, after=None)`: subscribe with a replay cursor on a relay started with `--replay-pattern`; returns a `ResumableSubscription` with `cursor()` and `unsubscribe()`. Save `cursor()` and pass it as `after` to resume.
- `set(address, value, ttl=None, absolute=False)`: set a param (optional TTL in seconds)
- `get(address, timeout=5.0)`: get a param's value; raises `NotFoundError` at once when a 5.0 router has none
- `emit(address, payload=None)`: emit an event
- `stream(address, value)`: send a stream sample
- `gesture(address, gesture_id, phase, payload=None)`: send a gesture phase (`start`, `move`, `end`, `cancel`)
- `timeline(address, keyframes, loop=False, start_time=None, duration=None)`: send a timeline; `timeline_from(value)` reads one back
- `bundle(messages, at=None)`: send a bundle of `{'set': [address, value]}` and `{'emit': [address, payload]}` entries, at a server time if given
- `cached(address)`: get the cached value
- `time()`: get the server time (microseconds)

### Properties

- `connected`: whether the client is connected
- `session_id`: the session ID
- `server`: the router's WELCOME as a `ServerInfo` (`name`, `version`, `features`), or `None` before connecting

### Callbacks

- `on_connect(callback)`: register a connect callback
- `on_disconnect(callback)`: register a disconnect callback; it is called with the reason (`def cb(reason)`)
- `on_error(callback)`: register an error callback; router errors arrive as `RouterError` (`code`, `address`)

## Address Patterns

CLASP supports wildcard patterns:

- `*`: one path segment
- `**`: any number of path segments (at the end of a pattern, at least one)

Examples:
- `/lumen/layer/*/opacity`: all layer opacities
- `/lumen/**/enabled`: all enabled properties

## Documentation

Full documentation: [docs.clasp.to/sdk/python](https://docs.clasp.to/sdk/python).

## License

MIT

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
