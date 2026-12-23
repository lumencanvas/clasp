---
title: WASM Transforms
description: Custom signal transforms via LensVM WebAssembly modules
order: 1
---

# WASM Transforms

CLASP supports custom signal transforms written as WebAssembly modules using the LensVM protocol. This lets you author transforms in Rust (or any language that compiles to `wasm32-unknown-unknown`) and load them at runtime without modifying CLASP source code.

## Why WASM Transforms

CLASP ships 18+ built-in transform types (scale, clamp, expression, curve, quantize, etc.). These cover common use cases, but some needs are domain-specific:

- Custom easing or response curves for lighting
- Lookup tables and calibration for a particular sensor
- Normalization or unit conversion in a domain of your own

A WASM module runs in a sandbox: it cannot access the filesystem or interfere with other transforms. It has no time limit, so a module that never returns blocks whatever called it.

### No state between values

Every call runs in a new instance of the module, so a lens keeps nothing from one value to the next. Filters, PID controllers, debouncing and averages need earlier values and do not work as lenses. For smoothing, use the built-in `smooth` transform.

## How It Works

A WASM transform is a compiled `.wasm` file that implements the LensVM protocol. The CLASP host loads the module, feeds signal values through it, and reads the transformed output.

```
Signal In --> [WASM Module] --> Signal Out
               |
               set_param(config)
               next() --> input value
               transform() --> output value
```

Each module can optionally implement an `inverse()` function for bidirectional transforms (e.g., encoding/decoding).

## Using WASM Transforms

### In the Bridge UI

1. Create or edit a signal route
2. Set the transform type to "WASM (LensVM module)"
3. Enter a module name and a module ID
4. Configure parameters (JSON) for the module

The Bridge app stores these with the route but does not run the module yet: the route passes the value through unchanged, and the preview shows only `out = name(in)`.

### In Rust (Server-Side)

Enable the `lens` feature on `clasp-bridge`:

```toml
[dependencies]
clasp-bridge = { version = "5.0", features = ["lens"] }
```

This adds the `Transform::Wasm` variant, which names a module and its parameters. It is only a description: `Transform::apply` logs a warning and passes the value through, so your code loads the module and runs it with a `LensHost`:

```rust
use clasp_bridge::Transform;
use serde_json::json;

let transform = Transform::Wasm {
    module_id: "scale-lens".to_string(),
    params: Some(json!({"scale_factor": 2.0, "offset": 0.5})),
};
```

Run a module with `clasp-lens` (`clasp-lens = "5.0"` in your dependencies):

```rust
use clasp_lens::LensHost;
use serde_json::json;

// Load a WASM module
let wasm_bytes = std::fs::read("my-transform.wasm")?;
let mut host = LensHost::new(&wasm_bytes)?;

// Configure parameters
host.set_params(json!({"scale_factor": 2.0, "offset": 0.5}));

// Transform a value
let input = json!({"value": 0.25});
let output = host.transform(&input)?;
// output = {"value": 1.0}  (0.25 * 2.0 + 0.5)

// Inverse (if supported)
if host.has_inverse() {
    let restored = host.inverse(&output)?;
    // restored = {"value": 0.25}
}
```

### In the Relay

`clasp-relay` built with the `lens` feature runs lenses on writes: see `--lenses` in the [relay CLI reference](../reference/relay-cli.md). It passes the value itself, such as `0.5`, not `{"value": 0.5}`, and takes the result as the new value. If the lens fails or returns end of stream, the value is stored as sent.

## LensVM Protocol

WASM modules must export these functions:

| Export | Signature | Required | Description |
|--------|-----------|----------|-------------|
| `alloc` | `(i64) -> i32` | Yes | Allocate N bytes in WASM memory, return pointer |
| `transform` | `() -> i32` | Yes | Run forward transform, return pointer to result |
| `inverse` | `() -> i32` | No | Run inverse transform, return pointer to result |
| `set_param` | `(i32) -> i32` | No | Receive configuration, return pointer to status |

It must also export its linear memory as `memory`, which a Rust `cdylib` does by default. And it imports this function from the `"lens"` module:

| Import | Signature | Description |
|--------|-----------|-------------|
| `lens::next` | `() -> i32` | Pull the next input item from the host |

### Transport Buffer Format

Data crosses the WASM boundary as a transport buffer:

```
[TypeId: i8] [Length: u32 LE] [Payload: bytes]

TypeId values:
  -1 = error (payload is UTF-8 error string)
   0 = nil (no length/payload)
   1 = JSON item (payload is JSON bytes)
 127 = end of stream (no length/payload)
```

The host encodes input values as JSON items and writes them into WASM memory via `alloc()`. The module reads them via `next()`, processes them, and returns a transport buffer pointer from `transform()`.

## Performance

A `LensHost` compiles the module once, when it is created. Each transform call then creates a new instance, writes the parameters and the input into its memory, and runs the transform function. Measure that cost at your signal rate before you put a lens on a fast path; the relay runs each lens for one write at a time.

Built-in transforms are faster for simple operations (scale, clamp, etc.) since they avoid the WASM boundary overhead. Use WASM transforms for operations that are too complex for the expression engine or need external library code.

## Feature Flag

WASM transform support is behind the `lens` Cargo feature flag. It is not included in the default feature set to avoid pulling in the `wasmtime` runtime for deployments that don't need custom transforms.

```toml
# Enable WASM transforms
clasp-bridge = { version = "5.0", features = ["lens"] }
```

The Bridge app (Electron) has a browser-side LensVM host on the built-in WebAssembly API (`apps/bridge/src/lib/wasm-transform.ts`), with no additional dependencies, but its routes and preview do not call it yet.
