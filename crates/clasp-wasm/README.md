# clasp-wasm

WebAssembly bindings for CLASP (Creative Low-Latency Application Streaming Protocol).

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **Browser Support** - Use CLASP directly in web browsers
- **wasm-bindgen** - Seamless JavaScript interop
- **Callbacks** - The connection opens in the background; callbacks report what happens

Most browser apps should use the JavaScript client, [`@clasp-to/core`](https://docs.clasp.to/sdk/javascript), which does more: this crate has no reconnect, no round-trip `get` and no callback per subscription.

## Installation

Not published on npm. Build it from the repository:

```bash
cd crates/clasp-wasm
wasm-pack build --target web   # writes pkg/
```

## Usage

```javascript
import init, { ClaspWasm } from './pkg/clasp_wasm.js';

await init();

// Connects at once. With a token: ClaspWasm.newWithToken(url, token)
const client = new ClaspWasm('ws://localhost:7330');

// One callback gets every message; there is none per subscription
client.set_on_message((address, value) => {
  console.log(`${address} =`, value);
});
client.set_on_error((error) => console.error(error));
client.set_on_disconnect((reason) => console.log('closed', reason));

client.set_on_connect(() => {
  const id = client.subscribe('/lights/**');
  client.set('/lights/brightness', 0.75);
  client.emit('/cues/go', null);

  // Later: the last value received for an address, or null (no request is sent)
  // client.get('/lights/brightness');
  // client.unsubscribe(id);
  // client.close();
});
```

## Building

```bash
# Install wasm-pack
cargo install wasm-pack

# Build for web
wasm-pack build --target web

# Build for Node.js
wasm-pack build --target nodejs
```

## Documentation

Full documentation: [docs.clasp.to/sdk/javascript](https://docs.clasp.to/sdk/javascript).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
