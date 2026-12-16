# clasp-lens

Runs LensVM WASM modules as CLASP signal transforms.

A lens is a WASM module compiled with `lens_sdk` that exports `alloc` and `transform`, and optionally `inverse` and `set_param`. `LensHost` loads one and runs it on JSON values:

```rust
use clasp_lens::LensHost;

let mut lens = LensHost::new(&std::fs::read("scale.wasm")?)?;
lens.set_params(serde_json::json!({ "factor": 2.0 }));
let out = lens.transform(&serde_json::json!(0.5))?;
if lens.has_inverse() {
    let back = lens.inverse(&out)?;
}
```

`clasp-relay --features lens --lenses lenses.json` runs a lens on every write to a matching address. See the `--lenses` section of the [relay CLI reference](https://github.com/lumencanvas/clasp/blob/main/docs/reference/relay-cli.md).

## License

MIT OR Apache-2.0
