# clasp-bridge-host

Run [CLASP](https://clasp.to) protocol bridges against a router: the loop
that joins a bridge to a router client, and a host that keeps a set of
bridges running.

- **`forward`** joins one bridge from [`clasp-bridge`](https://crates.io/crates/clasp-bridge)
  to a router client. What the bridge receives from its protocol goes to the
  router; what the router delivers under the bridge's namespace goes out
  through the bridge, without the bridge's own input coming back to it.
- **`Host`** runs a set of `HostedBridge`s. It starts each, starts a failed
  one again after a growing wait (1 s, doubling to a minute), applies a new
  set by restarting only the bridges that changed, and reports each
  bridge's status: running, starting, trying again and why, or waiting for
  its settings to be fixed, with messages each way and what it opens.
- **`BridgeTokens`** gives each bridge a token for its namespace only, for a
  router that hosts bridges itself and checks tokens.

`clasp bridge` (in `clasp-cli`) runs one bridge with `forward`. The CLASP
relay runs a set with `Host`, each bridge connected to its own router in
the same process.

## A host

```rust
use std::sync::Arc;
use clasp_bridge_host::{Connect, Host, HostedBridge};
use clasp_client::Clasp;

async fn run() {
    let connect: Connect = Arc::new(|_who| {
        Box::pin(async {
            Clasp::connect_to("ws://localhost:7330")
                .await
                .map(Arc::new)
                .map_err(|e| e.to_string())
        })
    });
    let host = Host::new(connect);

    let desk: HostedBridge = serde_json::from_str(
        r#"{"id": "desk", "protocol": "osc", "addr": "0.0.0.0:9000", "output": "10.0.0.20:8000"}"#,
    ).unwrap();
    desk.check().expect("this build has OSC, and the options are good");
    host.apply(vec![desk]).await;

    for status in host.statuses() {
        println!("{} {:?} in {} out {}", status.id, status.phase, status.counts.to_router, status.counts.from_router);
    }
    host.shutdown().await;
}
```

`connect` is given the bridge's id and namespace, so a host can give each
bridge a client of its own.

## Features

One per protocol, passed to `clasp-bridge`: `osc`, `midi`, `artnet`, `sacn`,
`dmx`, `mqtt`, `websocket`, `http`, `socketio`; and the industrial gateways
of `clasp-industrial`: `modbus`, `modbus-rtu`, `opcua`, `opcua-server`, `s7`,
`melsec`, `fins`, `mtconnect`, `opcua-pubsub`, `knx`, `iec104`, `iec61850`,
`can` (CAN, J1939 and CANopen), `mbus`, `logix`, `ads`, `bacnet`,
`sparkplug` and `mqtt-profiles`. None are on by default. The crate needs
Rust 1.89, 1.90 with `iec61850` and 1.95 with `bacnet`.
`protocols()` lists the protocols a build has, with what each takes, for a
form that builds a bridge; `devices()` lists the serial and MIDI ports a
bridge could use.

## A bridges file

`BridgesFile` reads and writes the JSON a host keeps its bridges in,
written whole and readable by its owner only, since options may hold a
password:

```json
{ "bridges": [ { "id": "desk", "protocol": "osc", "options": { "namespace": "/stage" } } ] }
```

`HostedBridge::redacted` hides secret options for display, and
`keep_secrets_from` puts them back into an edit that kept them.

## License

MIT OR Apache-2.0
