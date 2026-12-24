---
title: Transforms
description: Signal value transformation system
order: 0
---

# Transforms

CLASP transforms modify signal values as they flow through routes. Every signal route can have a transform applied between its source and target endpoints.

## Built-in Transforms

The Bridge app has 18 transform types, with no additional dependencies:

| Category | Types |
|----------|-------|
| Passthrough | direct |
| Arithmetic | scale, invert, negate, modulo, power |
| Limiting | clamp, deadzone, threshold, gate, trigger, toggle |
| Smoothing | smooth (EMA), quantize, round |
| Curves | curve (linear, ease-in, ease-out, ease-in-out, exponential, logarithmic) |
| Custom | expression (math), javascript (code) |

## WASM Transforms

For operations too complex for the built-in types, CLASP supports custom transforms written as WebAssembly modules using the LensVM protocol.

WASM transforms run in a sandbox and cannot access the filesystem. Each value is transformed in a new instance of the module, so a lens keeps no state between values.

The source of three example lenses (`lowpass`, `hysteresis`, `moving-average`) is in `lenses/`. They need earlier values, so under the current host they do not filter: see `lenses/README.md`. To smooth a signal, use the built-in `smooth` transform.

See [WASM Transforms](wasm-transforms.md) for usage details and [Authoring Lenses](authoring-lenses.md) for writing your own.

## Transforms in the Bridge App

In the bridge UI, select a transform type when creating or editing a signal route. The preview shows the transform formula. A WASM transform takes a module name, a module ID and parameters as JSON, but the Bridge app does not run the module yet: the route passes the value through unchanged.

## Transforms in Rust

The `clasp-bridge` crate provides its own `Transform` enum (scale, clamp, curve, smooth, expression, lookup, chain and others), which is not the same set as the Bridge app's. Its `lens` feature adds the `Transform::Wasm` variant, which your code runs with a `LensHost`; `Transform::apply` passes the value through unchanged:

```toml
clasp-bridge = { version = "5.0", features = ["lens"] }
```

The `clasp-lens` crate provides the `LensHost`, which loads a WASM module and runs it.
