# clasp-lens

Runs LensVM WASM modules as CLASP signal transforms.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

A lens is a WASM module, written with `lens_sdk` or by hand, that exports `memory`, `alloc` and `transform`, and optionally `inverse` and `set_param`. `LensHost` loads one and runs it on JSON values:

```rust,no_run
use clasp_lens::LensHost;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut lens = LensHost::new(&std::fs::read("scale.wasm")?)?;
    lens.set_params(json!({ "scale_factor": 2.0, "offset": 0.0 }));
    // The shape of the input is up to the lens.
    let out = lens.transform(&json!({ "value": 0.5 }))?;
    if lens.has_inverse() {
        let back = lens.inverse(&out)?;
        assert_eq!(back, json!({ "value": 0.5 }));
    }
    Ok(())
}
```

## No state between calls

`LensHost` starts a new instance of the module for every call, so nothing a lens keeps in memory survives to the next value. A lens can only use the value it is given and its parameters. Filters that need earlier values (low pass, hysteresis, moving average) do not work here.

A call has no time limit: a module that never returns blocks the caller.

`clasp-relay` built with the `lens` feature runs a lens on every write to a matching address (`--lenses lenses.json`). It passes the value itself, such as `0.5`, not `{"value": 0.5}`. See the `--lenses` section of the [relay CLI reference](https://github.com/lumencanvas/clasp/blob/main/docs/reference/relay-cli.md).

## License

MIT OR Apache-2.0
