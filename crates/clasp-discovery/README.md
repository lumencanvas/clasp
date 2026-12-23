# clasp-discovery

Network discovery for CLASP (Creative Low-Latency Application Streaming Protocol) devices and servers.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Features

- **mDNS/DNS-SD**: zero-configuration discovery on local networks
- **UDP Broadcast**: fallback discovery when mDNS is unavailable
- **Rendezvous Server**: WAN discovery via an HTTP API
- **Cascade Discovery**: `discover_all` combines mDNS, broadcast and rendezvous results
- **Auto-Keepalive**: automatic registration refresh with rendezvous server

## Feature Flags

| Feature | Description |
|---------|-------------|
| `mdns` | mDNS/DNS-SD discovery (default) |
| `broadcast` | UDP broadcast discovery (default) |
| `rendezvous` | WAN discovery via rendezvous server |

## Basic Usage

```rust
use clasp_discovery::Discovery;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut discovery = Discovery::new();

    // Start discovering devices
    let mut rx = discovery.start().await?;

    // Process discovery events
    while let Some(event) = rx.recv().await {
        match event {
            clasp_discovery::DiscoveryEvent::Found(device) => {
                println!("Found: {} at {:?}", device.name, device.endpoints);
            }
            clasp_discovery::DiscoveryEvent::Lost(id) => {
                println!("Lost device: {}", id);
            }
            clasp_discovery::DiscoveryEvent::Error(e) => {
                eprintln!("Discovery error: {}", e);
            }
        }
    }

    Ok(())
}
```

## WAN Discovery (Rendezvous)

For discovery across the internet, use the rendezvous feature:

```toml
[dependencies]
clasp-discovery = { version = "5.0", features = ["rendezvous"] }
```

```rust
use clasp_discovery::{Discovery, DiscoveryConfig, DeviceRegistration};
use std::time::Duration;

let config = DiscoveryConfig {
    // A relay started with --rendezvous-port, or a standalone server
    rendezvous_url: Some("http://rendezvous.example.com:7340".into()),
    rendezvous_refresh_interval: Duration::from_secs(120),
    rendezvous_tag: Some("studio".into()),
    ..Default::default()
};

let mut discovery = Discovery::with_config(config);

// Register this device (starts automatic keepalive)
discovery.register_with_rendezvous(DeviceRegistration {
    name: "My Device".into(),
    endpoints: [("ws".into(), "wss://my-device.local:7330".into())].into(),
    tags: vec!["studio".into()],
    ..Default::default()
});

// Discover all devices (mDNS → broadcast → rendezvous)
let devices = discovery.discover_all().await?;

// Or discover WAN devices only
let wan_devices = discovery.discover_wan().await?;
```

`Discovery` sends no token, so it works only with a rendezvous server on a relay without auth. With auth, registering and discovering need a token: use `RendezvousClient::new(url).with_token(token)`. Only the client that registered a device can refresh or unregister it, because it keeps the secret the server returned.

## Rendezvous Server

The rendezvous server is **built into the CLASP relay server**, but off unless you give it a port:

```bash
clasp-relay --ws-port 7330 --rendezvous-port 7340
```

You can also run a standalone rendezvous server:

```rust
use clasp_discovery::rendezvous::{RendezvousServer, RendezvousConfig};

let server = RendezvousServer::new(RendezvousConfig {
    ttl: 300,           // 5 minute registration TTL
    cleanup_interval: 60,
    ..Default::default()
});

server.serve("0.0.0.0:7340").await?;
```

## mDNS Service Type

CLASP uses the service type `_clasp._tcp.local` for mDNS discovery.

## Documentation

Full documentation: [docs.clasp.to/server/discovery](https://docs.clasp.to/server/discovery).

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
