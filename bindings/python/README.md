# CLASP Python Client

A Python client for the CLASP protocol - Creative Low-Latency Application Streaming Protocol for creative tools communication.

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

`connect`, `close`, `set`, `get`, `emit`, `stream` and `bundle` are coroutines: `await` them.

- `connect()` - Connect to server
- `close()` - Close connection
- `subscribe(pattern, callback)` - Subscribe to address pattern
- `on(pattern)` - Decorator for subscriptions
- `subscribe_resumable(pattern, callback, after=None)` - Subscribe with a replay cursor on a relay started with `--replay-pattern`; returns a `ResumableSubscription` with `cursor()` and `unsubscribe()`. Save `cursor()` and pass it as `after` to resume.
- `set(address, value, ttl=None, absolute=False)` - Set parameter value (optional TTL in seconds)
- `get(address)` - Get parameter value
- `emit(address, payload)` - Emit event
- `stream(address, value)` - Send stream sample
- `bundle(messages, at)` - Send atomic bundle
- `cached(address)` - Get cached value
- `time()` - Get server time (microseconds)

### Properties

- `connected` - Check if connected
- `session_id` - Get session ID

### Callbacks

- `on_connect(callback)` - Register connect callback
- `on_disconnect(callback)` - Register disconnect callback; it is called with the reason (`def cb(reason)`)
- `on_error(callback)` - Register error callback

## Address Patterns

CLASP supports wildcard patterns:

- `*` - Match single path segment
- `**` - Match multiple path segments

Examples:
- `/lumen/layer/*/opacity` - All layer opacities
- `/lumen/**/enabled` - All enabled properties

## Documentation

Full documentation: [docs.clasp.to/sdk/python](https://docs.clasp.to/sdk/python).

## License

MIT

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
