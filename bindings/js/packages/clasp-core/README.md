# @clasp-to/core

JavaScript/TypeScript client for CLASP (Creative Low-Latency Application Streaming Protocol).

[![npm](https://img.shields.io/npm/v/@clasp-to/core)](https://www.npmjs.com/package/@clasp-to/core)
[![License](https://img.shields.io/npm/l/@clasp-to/core)](LICENSE)

## Installation

```bash
npm install @clasp-to/core
```

Works in browsers and in Node.js 22 or later. On an older Node.js, which has no `WebSocket`, install `ws` and set it before you connect:

```javascript
import { WebSocket } from 'ws';
globalThis.WebSocket ??= WebSocket;
```

For encrypted rooms, accounts and config builders on top of this client, use [`@clasp-to/sdk`](https://www.npmjs.com/package/@clasp-to/sdk).

## Quick Start

```typescript
import { ClaspBuilder } from '@clasp-to/core';

// Connect to a CLASP relay
const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .connect();

// Subscribe to parameter changes
client.on('/lumen/layer/*/opacity', (value, address) => {
  console.log(`${address} = ${value}`);
});

// Set a parameter
client.set('/lumen/layer/0/opacity', 0.75);

// Get a parameter
const opacity = await client.get('/lumen/layer/0/opacity');

// Emit an event
client.emit('/cue/fire', { id: 'intro' });

// Stream high-rate data
client.stream('/fader/1', 0.5);

// Close when done
client.close();
```

## API

### ClaspBuilder

```typescript
const client = await new ClaspBuilder(url)
  .withName('Client Name')        // Set client name
  .withReconnect(true, 5000)      // Auto-reconnect with interval
  .connect();
```

### Clasp Client

#### Reading

- `get(address)`: Get parameter value, from the cache while a subscription keeps it current and from the relay otherwise
- `getOptional(address)`: As `get`, but `undefined` when nothing is set there
- `on(pattern, callback, { maxRate?, epsilon? })`: Subscribe to an address pattern; the callback gets `(value, address, meta)`. `meta` holds the revision of a param
- `subscribeResumable(pattern, callback, { after? })`: Subscribe with a replay cursor on a relay started with `--replay-pattern`. Returns `{ id, cursor(), unsubscribe() }`; save `cursor()` and pass it as `after` to resume. See the [Event Replay docs](https://docs.clasp.to/core/replay)
- `cached(address)`: Get cached value (sync)

#### Writing

- `set(address, value, options?)`: Set parameter (stateful). Options: `ttl` in seconds (`0` never expires), `absolute`, `lock`, `unlock`, `revision`. See [State](https://docs.clasp.to/core/state)
- `emit(address, payload?)`: Emit event (ephemeral)
- `stream(address, value)`: Stream sample (high-rate)
- `gesture(address, id, phase, payload?)`: Touch or pen input; the phase is `start`, `move`, `end` or `cancel`. `gesture(address, { id, phase, ...payload })` works too
- `timeline(address, keyframes, { loop?, startTime?, duration? })` or `timeline(address, { keyframes, loop, startTime, duration })`: Keyframe automation; subscribers read it with `timelineFrom(value)`

These do not wait for an answer. When the relay refuses one, the client logs the error and keeps it for `getLastError()`.

#### Bundles

```typescript
// Atomic bundle
client.bundle([
  { set: ['/light/1', 1.0] },
  { set: ['/light/2', 0.0] }
]);

// Scheduled bundle
client.bundle([...], { at: client.time() + 100000 }); // 100ms later
```

#### Utilities

- `time()`: Get server-synced time (microseconds)
- `connected`: Check connection status
- `session`: This connection's session id
- `server`: The relay's `{ name, version, features }` from its WELCOME, or `null` before connecting
- `getLastError()`, `clearError()`: The last error the relay sent
- `onConnect`, `onDisconnect`, `onReconnect`, `onError`: Connection callbacks; `onReconnect` runs before each attempt, `onConnect` once one works
- `close()`, or its alias `disconnect()`: Close connection

### Address Patterns

CLASP supports wildcards in subscriptions:

| Pattern | Matches |
|---------|---------|
| `/lights/front` | Exact match |
| `/lights/*` | Single segment wildcard |
| `/lights/**` | Multi-segment wildcard (one or more segments, not `/lights` itself) |

## Browser Compatibility

`@clasp-to/core` works in Node.js and in browsers.

### Browser Support

| Browser | Version | Notes |
|---------|---------|-------|
| Chrome | 80+ | Full support |
| Firefox | 74+ | Full support |
| Safari | 15+ | Full support |
| Edge | 80+ | Full support (Chromium) |
| IE | Not supported | Use Edge |

### Bundle Size

| Build | Size | Gzipped |
|-------|------|---------|
| Script tag (`index.global.js`, minified) | 47 KB | 14 KB |
| ES module (`index.mjs`) | 74 KB | 17 KB |
| CommonJS (`index.js`) | 76 KB | 18 KB |

### CDN (Script Tag)

```html
<script src="https://unpkg.com/@clasp-to/core"></script>
<script>
  const client = new CLASP.Clasp('wss://your-server.com:7330');
  client.connect().then(() => {
    client.on('/sensor/*', (value, addr) => {
      document.getElementById('display').textContent = addr + ': ' + value;
    });
  });
</script>
```

Also available via jsDelivr:

```html
<script src="https://cdn.jsdelivr.net/npm/@clasp-to/core"></script>
```

### ES Module (Browser)

```html
<script type="module">
import { Clasp } from 'https://esm.sh/@clasp-to/core@4.4.0';

const clasp = new Clasp('wss://your-server.com:7330');
await clasp.connect();

clasp.on('/sensor/*', (value, addr) => {
  document.getElementById('display').textContent = `${addr}: ${value}`;
});
</script>
```

### Build Tool Integration

Works with all modern bundlers:

```javascript
// Vite, Rollup, esbuild, webpack 5+
import { Clasp } from '@clasp-to/core';
```

### React Example

```jsx
import { useEffect, useState, useRef } from 'react';
import { Clasp } from '@clasp-to/core';

function useClasp(url) {
  const clientRef = useRef(null);
  const [connected, setConnected] = useState(false);

  useEffect(() => {
    const client = new Clasp(url);
    clientRef.current = client;

    client.connect().then(() => setConnected(true));
    client.onDisconnect(() => setConnected(false));

    return () => client.close();
  }, [url]);

  return { client: clientRef.current, connected };
}

function Fader({ address }) {
  const { client, connected } = useClasp('ws://localhost:7330');
  const [value, setValue] = useState(0);

  useEffect(() => {
    if (!client || !connected) return;

    const unsub = client.on(address, (v) => setValue(v));
    return unsub;
  }, [client, connected, address]);

  const handleChange = (e) => {
    const v = parseFloat(e.target.value);
    setValue(v);
    client?.set(address, v);
  };

  return (
    <input
      type="range"
      min="0"
      max="1"
      step="0.01"
      value={value}
      onChange={handleChange}
      disabled={!connected}
    />
  );
}
```

### Known Limitations

- **No mDNS discovery**: Browsers cannot perform mDNS lookups. Provide explicit server URLs.
- **No raw UDP/TCP**: Only WebSocket transport is available in browsers.
- **Secure pages**: A page served over `https://` can connect only to `wss://`, except to localhost.

## Documentation

- [Two Browser Tabs](https://docs.clasp.to/getting-started/two-browser-tabs): the shortest start
- [JavaScript SDK](https://docs.clasp.to/sdk/javascript): the guide
- [JavaScript API](https://docs.clasp.to/reference/js-api): every method

## License

MIT

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
