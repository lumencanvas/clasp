---
title: Docker Deployment
description: Build and run CLASP relay with Docker
order: 4
---

# Docker Deployment

The relay ships with a Dockerfile in `deploy/relay/` that builds the relay from the crates published on crates.io, not from the repository source.

## Building

Build the relay image from the deploy directory:

```bash
cd deploy/relay
docker build -t clasp-relay .
```

The Dockerfile always builds with `--features full`; there is no build argument to choose features. It needs a Rust 1.89 or later builder image: the relay's SQLite library (rusqlite 0.44) requires it.

**Building from the repository source.** The `deploy/relay` Dockerfile removes the `[patch.crates-io]` section that points the relay at the repository's crates, so it can only build a relay whose crates are already published. To build an image from this checkout instead, including crates or changes not yet published to crates.io, use the `Dockerfile` at the repository root:

```bash
# from the repository root
docker build -t clasp-relay .                  # the relay, --features full
docker build -t clasp-cli --target cli .       # the clasp CLI, for clasp bridge
```

The released image, `ghcr.io/lumencanvas/clasp-relay:<version>`, is built from this root `Dockerfile`, and is what the 1-Click Deploy and `deploy/droplet` run.

The root image's default command is `--ws-port 7330 --health-port 7360 --app-config /etc/clasp/chat.json`, with the same health check. The CLI image runs `clasp`, so `docker run --rm clasp-cli bridge -b mqtt -a mqtts://broker.example.com -r ws://relay:7330` runs a bridge. USB devices (DMX interfaces, MIDI) need the device passed in with `--device`, and multicast protocols (sACN, Art-Net broadcast) usually need `--network host`.

The `deploy/relay` image's default command is `--ws-port 7330 --health-port 7360 --name relay.clasp.chat --app-config /etc/clasp/chat.json`, with a health check on `http://localhost:7360/healthz`. Arguments given to `docker run` replace that command, so pass `--health-port 7360` yourself if you keep the built-in health check.

## Running

**Basic: WebSocket only:**

```bash
docker run -p 7330:7330 clasp-relay
```

The default command loads the chat app config, so its write and visibility rules apply to `/chat/...` addresses even without auth. Pass a command of your own to run without them.

**With auth:**

```bash
docker run \
  -p 7330:7330 \
  -p 7350:7350 \
  -v clasp-data:/data \
  -v ./config:/config:ro \
  clasp-relay --auth-port 7350 --auth-db /data/relay-auth.db --app-config /config/app.json
```

Give `--auth-port` an app config whose `scopes` templates fit your application. With `--auth-port` and no app config, guest and registered tokens grant `read:/**` and `write:/**`, as in 4.5, and the relay logs a warning, unless `--no-guest` and `--no-register` turn both of those endpoints off. A token issued without scope templates (a login, with both off) grants nothing. The image copies `deploy/relay/config/chat.json` to `/etc/clasp/`, and its default command passes `--app-config /etc/clasp/chat.json`. A command of your own replaces that: pass `--app-config` yourself (without it the relay still finds the file, with a deprecation warning).

**With persistence:**

```bash
docker run \
  -p 7330:7330 \
  -v clasp-data:/data \
  clasp-relay \
    --journal /data/journal.db \
    --persist /data/state.json
```

**With TLS:**

```bash
docker run \
  -p 7330:7330 \
  -v ./certs:/certs:ro \
  clasp-relay \
    --ws-tls \
    --cert /certs/cert.pem \
    --key /certs/key.pem
```

`--ws-tls` is what makes the port `wss://`; `--cert` and `--key` alone do not. See [TLS Setup](../auth/tls.md).

## Environment Variables

| Variable     | Default | Description                              |
| ------------ | ------- | ---------------------------------------- |
| `RUST_LOG`   | `info`  | Log level: `trace`, `debug`, `info`, `warn`, `error` |
| `LOG_FORMAT` | `text`  | Set to `json` for structured log output  |

Pass environment variables with `-e`:

```bash
docker run -e RUST_LOG=debug -e LOG_FORMAT=json -p 7330:7330 clasp-relay
```

## Volumes

Mount volumes for any data that should survive container restarts.

| Mount point | Purpose                                  |
| ----------- | ---------------------------------------- |
| `/data`     | Persistence: journal, snapshots, auth DB |
| `/config`   | App config JSON files                    |
| `/certs`    | TLS certificates and keys                |

The relay runs as user and group 999. A host directory mounted at `/data` must be writable by them (`chown -R 999:999 <dir>`); named volumes need nothing.

Example with all volumes:

```bash
docker run \
  -p 7330:7330 \
  -p 7350:7350 \
  -v clasp-data:/data \
  -v ./config:/config:ro \
  -v ./certs:/certs:ro \
  clasp-relay \
    --auth-port 7350 \
    --auth-db /data/relay-auth.db \
    --journal /data/journal.db \
    --persist /data/state.json \
    --app-config /config/app.json \
    --ws-tls \
    --cert /certs/cert.pem \
    --key /certs/key.pem
```

## Health Checks

Start the relay with `--health-port` and probe `/healthz` (the process is up) or `/readyz` (it accepts clients; it turns not ready during shutdown):

```dockerfile
HEALTHCHECK --interval=30s --timeout=5s --retries=3 \
  CMD curl -sf http://localhost:7360/healthz || exit 1
```

The health server listens on 127.0.0.1 unless `--health-host` says otherwise. That is enough for a `HEALTHCHECK` inside the container; a probe from another container (a reverse proxy) or a published health port needs `--health-host 0.0.0.0`. The auth HTTP server has no health endpoint. Use this port, not an HTTPS request to the WebSocket port, for probes: with `--ws-tls` such a request gets an empty reply.

## Docker Compose

A Compose configuration with auth, persistence and TLS in the relay. The auth API on 7350 is plain HTTP: put it behind a reverse proxy before passwords cross a network, as the [1-Click Deploy](digitalocean-marketplace.md) and `deploy/droplet` do.

```yaml
services:
  relay:
    image: clasp-relay
    build:
      context: deploy/relay
    ports:
      - "7330:7330"
      - "7350:7350"
    environment:
      RUST_LOG: "info"
      LOG_FORMAT: "json"
    command: >
      --auth-port 7350
        --health-port 7360
        --auth-db /data/relay-auth.db
        --admin-token /data/admin.token
        --cors-origin https://app.yourdomain.com
        --journal /data/journal.db
        --persist /data/state.json
        --persist-interval 30
        --app-config /config/app.json
        --param-ttl 3600
        --max-sessions 500
        --ws-tls
        --cert /certs/cert.pem
        --key /certs/key.pem
    volumes:
      - relay-data:/data
      - ./config:/config:ro
      - ./certs:/certs:ro
    restart: unless-stopped
    ulimits:
      nofile: { soft: 1048576, hard: 1048576 }
    healthcheck:
      test: ["CMD", "curl", "-sf", "http://localhost:7360/healthz"]
      interval: 30s
      timeout: 5s
      retries: 3

volumes:
  relay-data:
```

The relay writes a new admin token to `/data/admin.token` on first start.

Start:

```bash
docker compose up -d
```

View logs:

```bash
docker compose logs -f relay
```

## Next Steps

- [Cloud Deployment](cloud.md): deploy containers to a cloud provider
- [Production Checklist](production-checklist.md): verify your deployment is hardened
- [Operations](operations.md): backups, monitoring, upgrades
