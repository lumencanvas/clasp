# Example CLASP Lenses

Source of three LensVM WASM transform modules. Build them yourself; no compiled `.wasm` files are shipped.

**They do not filter yet.** Each needs the values before the current one, and `clasp-lens`, the host that the relay and the bridge app's preview follow, starts a new instance of the module for every value. So `lowpass` and `moving-average` return their input unchanged, and `hysteresis` returns 0.0 between its thresholds. They work in a host that keeps one instance for each address. For smoothing in a bridge, use the built-in `smooth` transform of `clasp-bridge`, which does keep state.

They also expect `{"value": 0.5}`, while `clasp-relay --lenses` passes the value itself (`0.5`), which they refuse; the relay then stores the value as sent.

## The Lenses

| Lens | Parameters | In a host that keeps its instance |
|------|-----------|-------------|
| **lowpass** | `alpha: 0.0-1.0` | First-order IIR low-pass filter. Higher alpha = more smoothing. |
| **hysteresis** | `low: f64, high: f64` | Schmitt trigger. Outputs 1.0 above high, 0.0 below low, holds between. |
| **moving-average** | `window: usize` | Simple moving average over N recent samples. |

## Building

Each lens is a standalone Rust crate that compiles to `wasm32-unknown-unknown`:

```bash
# Build a single lens
cd lenses/lowpass
cargo build --target wasm32-unknown-unknown --release

# Output: target/wasm32-unknown-unknown/release/lens_lowpass.wasm
```

Build all lenses:

```bash
for dir in lenses/*/; do
  (cd "$dir" && cargo build --target wasm32-unknown-unknown --release)
done
```

Requires: `rustup target add wasm32-unknown-unknown`

## Writing Your Own

See [Authoring Lenses](https://docs.clasp.to/transforms/authoring-lenses) for a guide on writing custom lenses.

Each lens must export `alloc` and `transform`, and import `next` from the `"lens"` module. Optional exports: `inverse` (for bidirectional transforms) and `set_param` (for configurable parameters).
