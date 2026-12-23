# CLASP Quick Reference

The full API on one page is in the [LLM Reference](docs/reference/llm-reference.md), which is also the best page for people who want it short.

## Connection
```javascript
import { Clasp } from '@clasp-to/core';

const clasp = new Clasp('ws://localhost:7330');
await clasp.connect();
```

## Reading
```javascript
// Get current value
const value = await clasp.get('/lumen/layer/0/opacity');

// Subscribe to changes
clasp.on('/lumen/layer/*/opacity', (value, address) => {
  console.log(`${address} = ${value}`);
});

// With options
clasp.on('/controller/*', callback, { maxRate: 30, epsilon: 0.01 });
```

## Writing
```javascript
// Set param (stateful)
clasp.set('/lumen/layer/0/opacity', 0.75);

// Emit event (ephemeral)
clasp.emit('/cue/fire', { id: 'intro' });

// Stream (high-rate)
clasp.stream('/fader/1', 0.5);
```

## Bundles (Atomic)
```javascript
clasp.bundle([
  { set: ['/light/1', 1.0] },
  { set: ['/light/2', 0.0] }
]);

// Scheduled
clasp.bundle([...], { at: clasp.time() + 100000 });  // 100ms later
```

## Signal Types

| Type | Use | QoS | State? |
|------|-----|-----|--------|
| Param | Current values, with a revision | Confirm | Y |
| Event | Triggers | Confirm | N |
| Stream | High-rate data | Fire | N |
| Gesture | Touch/motion | Fire | N |
| Timeline | Automation | Commit | N |

## Discovery
```javascript
// mDNS service: _clasp._tcp.local
// UDP broadcast: port 7331 (no router answers it yet)

// In browser (no native discovery):
const clasp = new Clasp('wss://192.168.1.42:7330');
```

## Frame Format (4 bytes minimum)
```
[0]    Magic 'S' (0x53)
[1]    Flags [QoS:2][TS:1][encrypted:1][compressed:1][version:3]
[2-3]  Payload length (uint16 BE)
[4+]   Payload (binary encoded)
```

## Binary Encoding

SET message format:
```
[0]    Type 0x21
[1]    Flags [has_rev:1][lock:1][unlock:1][has_ttl:1][vtype:4]
[2-3]  Address length
[4..N] Address (UTF-8)
[N+1..] Value (per vtype)
[opt]  Revision (u64 BE if has_rev)
[opt]  TTL (u32 BE if has_ttl: seconds, bit 31 = absolute)
```

## Bridge Mappings

### MIDI -> CLASP
```
Note On/Off  -> /midi/{dev}/ch/{ch}/note     Event
CC           -> /midi/{dev}/ch/{ch}/cc/{n}   Param 0-127
Pitch Bend   -> /midi/{dev}/ch/{ch}/bend     Param
({dev} is "default", channels are 0-15)
```

### OSC -> CLASP
```
/synth/cutoff ,f 0.5  ->  SET /osc/synth/cutoff 0.5
```

### CLASP -> DMX
```
/dmx/1/47  Param 0-255  ->  Universe 1, Ch 47
```

## Addresses
```
/namespace/category/instance/property
/lumen/scene/0/layer/3/opacity
/midi/default/ch/0/cc/74

Wildcards (subscribe only):
*   = one segment
**  = one or more segments at the end, zero or more in the middle

/lumen/scene/*/layer/**/opacity
```

## Common Ports
- WebSocket: 7330
- UDP Discovery: 7331 (no router answers it yet)
- mDNS: 5353 (standard)

## Error Codes
- 1xx: Protocol errors
- 2xx: Address errors
- 3xx: Permission errors
- 4xx: State errors (400 revision conflict, 401 lock held), plus 403 refused by a write rule, 410 replay history gone, 429 rate limit
- 5xx: Server errors

## Security
```
Scopes: read:/lumen/**   write:/lumen/layer/*/opacity   admin:/**
Tokens: cpsk_... (login, guest)   rtk_... (login, guest, with --token-signing-key)
        cap_... (signed, delegatable)   ent_... (registered devices)
```
See [Auth](docs/auth/README.md).

## Timing
```javascript
// Sync happens automatically on connect
// All timestamps: microseconds since the Unix epoch, on the server's clock

// Schedule for future
clasp.bundle([...], { at: clasp.time() + 500000 });  // 500ms
```
