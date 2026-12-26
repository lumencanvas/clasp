---
title: Discovery
description: Finding CLASP routers on a LAN or across the internet
order: 5
---

# Discovery

Clients can find a router without a hardcoded URL in three ways. Which ones work depends on what the router side runs and which SDK the client uses.

| Method | Scope | Router side | Client side |
|--------|-------|-------------|-------------|
| mDNS | LAN | `clasp-router --announce`, `clasp-relay --announce` (`announce` feature), or `ServiceAdvertiser` in Rust | Rust `clasp-discovery` |
| UDP broadcast | LAN | `BroadcastResponder` in Rust (port 7331) | Rust `clasp-discovery` |
| Rendezvous | WAN | `clasp-relay --rendezvous-port` hosts the registry; devices register over HTTP | Rust `clasp-discovery`, JS `@clasp-to/sdk` |

The production relay (`clasp-relay`) announces itself over mDNS only when it is built with the `announce` feature and started with `--announce` (the relay the CLASP Bridge bundles is built that way); it does not answer UDP broadcasts. It can host a rendezvous server, but it does not register itself with one. If clients need to find a relay automatically, register it with a rendezvous server yourself (see below) or publish its URL through DNS.

## mDNS

The standalone router announces itself as a `_clasp._tcp.local.` service when started with `--announce`:

```bash
clasp-router --listen 0.0.0.0:7330 --announce --name "Studio Router"
```

On Linux this needs a running mDNS responder (`avahi-daemon`); macOS has Bonjour built in.

In Rust, `clasp_discovery::mdns::ServiceAdvertiser` announces from your own program, and `Discovery` browses:

```rust
use clasp_discovery::Discovery;

let mut discovery = Discovery::new(); // mDNS and broadcast on by default
for device in discovery.discover_all().await? {
    println!("{} {:?}", device.name, device.ws_url());
}
```

`Discovery::start()` returns a channel of `DiscoveryEvent::Found`, `Lost` and `Error` events for continuous browsing.

## UDP Broadcast

UDP broadcast is a fallback for networks where mDNS is blocked. A client broadcasts a probe on port 7331 and every `BroadcastResponder` on the subnet answers with its name and port. Run a responder next to your router:

```rust
use clasp_discovery::broadcast::BroadcastResponder;

let responder = BroadcastResponder::bind(7331, "Studio Router".into(), vec!["param".into()]).await?;
tokio::spawn(async move { responder.run().await });
```

The client side is part of `Discovery` (`DiscoveryConfig::broadcast` and `broadcast_port`). Broadcasts do not cross routers or VLANs.

## Rendezvous Server

The rendezvous server is a small HTTP registry for discovery across the internet. Devices register their endpoints; clients list them.

### Host it on the relay

```bash
clasp-relay --rendezvous-port 7340 --rendezvous-ttl 300
```

| Flag | Default | Description |
|------|---------|-------------|
| `--rendezvous-port` | `0` (off) | Port for the rendezvous HTTP service |
| `--rendezvous-ttl` | `300` | Seconds before a registration expires |

The API:

| Route | Purpose |
|-------|---------|
| `POST /api/v1/register` | Register a device; returns `id`, `secret` and `ttl` |
| `GET /api/v1/discover?tag=` | List registered devices, optionally by `tag` or `feature`; `limit` (100 by default, at most 1000) |
| `POST /api/v1/refresh/:id` | Keep a registration alive |
| `DELETE /api/v1/unregister/:id` | Remove a registration |
| `GET /api/v1/health` | Health check |

Only a device's registrant can refresh or unregister it: send the `secret` from the register response as `Authorization: Bearer <secret>`. With `--auth-port`, registering and discovering also need a token the relay accepts, in the same header. A registration body is at most 4 KB; one source address (an IPv6 /64) can hold 10 registrations (429 past that) and the server 10,000 (503 when full; nothing is evicted).

### Register a relay

A registration lists the device's endpoints by name. The JS SDK uses `wss` if present, else `ws`; Rust's `Device::ws_url()` returns only the `ws` endpoint, so read `endpoints["wss"]` yourself:

```bash
curl -X POST http://rendezvous.example.com:7340/api/v1/register \
  -H 'Content-Type: application/json' \
  -H 'Authorization: Bearer <token>' \
  -d '{"name":"Prod Relay","endpoints":{"wss":"wss://relay.example.com"},"tags":["production"]}'
```

Refresh it before the TTL runs out (`POST /api/v1/refresh/<id>` with the returned secret), or it expires. In Rust, `RendezvousClient` does both and keeps the secret for you:

```rust
use clasp_discovery::rendezvous::RendezvousClient;

let client = RendezvousClient::new("http://rendezvous.example.com:7340").with_token(token);
let reg = client.register(registration).await?;
// before the TTL runs out:
client.refresh(&reg.id).await?;
```

`Discovery::register_with_rendezvous` registers and refreshes on a timer, but it sends no token, so it only works against a rendezvous server on a relay without auth.

### Discover through rendezvous

JavaScript:

```javascript
import { discover, watch } from '@clasp-to/sdk';

const routers = await discover({
  rendezvousUrl: 'http://rendezvous.example.com:7340',
  tag: 'production',
  token,            // only for a relay with auth
  timeout: 5000,
});
// [{ name: 'Prod Relay', url: 'wss://relay.example.com' }]

const stop = watch((event) => {
  // event.type is 'found', 'lost' or 'error'
  console.log(event.type, event.name, event.url);
}, { rendezvousUrl: 'http://rendezvous.example.com:7340', interval: 5000 });
```

`watch` polls the rendezvous server and reports a router as lost when it drops out of the list.

Rust: set `DiscoveryConfig::rendezvous_url` (and `rendezvous_tag`) and call `discover_wan()`, or `discover_all()` for LAN and WAN together. These send no token; against a relay with auth, call `RendezvousClient::with_token(..).discover(tag)` instead.

## Local probing (JavaScript)

Browsers cannot do mDNS or UDP. Without `rendezvousUrl`, `discover()` falls back to `discoverLocal()`, which probes ports 7330 to 7339 on this machine by calling `/auth/guest` on port + 20 (the usual `--auth-port` offset). It finds only relays on the same machine that run an auth listener at that offset.

The Python SDK has no discovery API; connect by URL.

## Manual Connection

Discovery is optional. Connecting by URL is the right choice when the address is known and stable (a cloud deployment with a DNS name), or when network policy blocks discovery:

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const client = await new ClaspBuilder('ws://192.168.1.50:7330')
  .withName('Manual Client')
  .connect();
```

## Next Steps

- [Relay Server](../deployment/relay.md): relay deployment and configuration
- [Federation](./federation.md): multi-site state sync
- [Getting Started](../getting-started/README.md): first connection tutorial
