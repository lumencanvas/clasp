---
title: Local Development
description: Run CLASP locally for development
order: 2
---

# Local Development

For local development, run the relay with no flags for a quick zero-config router, or use `docker compose` for a full relay setup with auth and persistence.

## Quick Router

The relay with no flags is a WebSocket router on port 7330. No auth, no persistence, no extra features. It is the fastest way to test SDK code against a live router.

```bash
cd deploy/relay
cargo run --release
# WebSocket: ws://0.0.0.0:7330
```

The router accepts all connections, routes all signals, and stores state in memory. When you stop it, everything is gone.

`clasp server` from the `clasp` CLI is not a router. It is a debug listener that prints what clients send it (QUIC on port 7331 by default) and does not route anything between clients.

## Docker Compose

For a local environment closer to production, use Docker Compose to run the relay with auth, persistence, and any features you need.

```yaml
services:
  relay:
    image: clasp-relay
    build:
      context: deploy/relay
    ports:
      - "7330:7330"
      - "7350:7350"
    command: >
      --auth-port 7350
        --auth-db /data/relay-auth.db
        --app-config /etc/clasp/chat.json
        --persist /data/state.json
        --cors-origin http://localhost:5173
    volumes:
      - relay-data:/data

volumes:
  relay-data:
```

Start it:

```bash
docker compose up
```

This gives you a relay with auth on port 7350, state snapshots in a persistent volume, and CORS configured for a Vite dev server on port 5173. The image builds from crates published on crates.io (see [Docker Deployment](docker.md)), so to try changes that are not published yet, run the relay from the repository with Cargo instead. The image holds the chat app's config at `/etc/clasp/chat.json`; name it with `--app-config`, as above (without the flag the relay still finds it, with a deprecation warning). To use your own scopes, mount your file and name it there.

## Environment Variables

| Variable     | Default | Description                              |
| ------------ | ------- | ---------------------------------------- |
| `RUST_LOG`   | `info`  | Log level: `trace`, `debug`, `info`, `warn`, `error` |
| `LOG_FORMAT` | `text`  | Set to `json` for structured log output  |

For verbose development logging:

```bash
cd deploy/relay && RUST_LOG=debug cargo run --release
```

## Connecting

Once the router or relay is running, connect from any SDK.

JavaScript:

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const clasp = await new ClaspBuilder('ws://localhost:7330').connect();
```

Python:

```python
from clasp import Clasp

clasp = Clasp('ws://localhost:7330')
await clasp.connect()
```

Rust:

```rust
use clasp_client::Clasp;

let client = Clasp::connect_to("ws://localhost:7330").await?;
```

## Next Steps

- [Relay Server](relay.md): understand the relay's full configuration
- [Docker Deployment](docker.md): build and run relay containers for staging or production
