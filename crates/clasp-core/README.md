# clasp-core

Core types and encoding for the CLASP (Creative Low-Latency Application Streaming Protocol).

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **Message Types**: Set, Publish, Subscribe, Bundle, Snapshot, etc.
- **Value Types**: Int, Float, Bool, String, Bytes, Array, Map, Null
- **Binary Encoding (v3)**: 55% smaller, 4x faster than JSON/MessagePack
- **Address Patterns**: Hierarchical addressing with wildcards (`*`, `**`)
- **Signal Types**: Param, Event, Stream, Gesture, Timeline

## Usage

```rust
use clasp_core::{codec, Message, SetMessage, Ttl, Value};

// Create a set message
let msg = Message::Set(SetMessage {
    address: "/lights/front/brightness".to_string(),
    value: Value::Float(0.75),
    revision: None,
    lock: false,
    unlock: false,
    ttl: Some(Ttl::Sliding(60)), // optional per-message TTL (60s sliding)
});

// Encode to v3 binary format
let encoded = codec::encode(&msg).unwrap();

// Decode (auto-detects v2/v3)
let (decoded, _frame) = codec::decode(&encoded).unwrap();
assert!(matches!(decoded, Message::Set(set) if set.value == Value::Float(0.75)));
```

## Binary Encoding

CLASP binary encoding is 55% smaller and 4 to 5 times faster than JSON/MessagePack:

| Metric | JSON | CLASP Binary |
|--------|------|--------------|
| SET size | ~80 bytes | 31 bytes |
| Encode | ~2M msg/s | 8M msg/s |
| Decode | ~2M msg/s | 11M msg/s |

## Address Patterns

CLASP uses hierarchical addresses with wildcard support:

| Pattern | Matches |
|---------|---------|
| `/lights/front` | Exact match |
| `/lights/*` | Single segment wildcard |
| `/lights/**` | Multi-segment wildcard: one or more segments, so not `/lights` itself |
| `/lights/zone5*` | Embedded wildcard |

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio)
