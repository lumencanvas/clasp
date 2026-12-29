# Deployment

## Architecture

The production relay (`deploy/droplet/`) runs behind Caddy on one domain. The chat SPA is static files served from any static host (see the [app README](../README.md#deploy-the-spa)), built with that domain as its relay URL.

```
          Browser (chat SPA from a static host)
                       │
                       v
              ┌────────────────┐
              │     Caddy       │  :443 (HTTPS)
              │  (reverse proxy)│  :80 (redirect)
              │  Auto TLS certs │
              └───────┬────────┘
                      │
          ┌───────────┴───────────┐
          │ /auth/*               │ everything else
          v                       v
  ┌──────────────────────────────────────┐
  │   CLASP Relay                        │
  │                                      │
  │   :7350 Auth HTTP   :7330 WebSocket  │
  │   :1883 MQTT (direct, not via Caddy) │
  │                                      │
  │   /data/ volume                      │
  │   ├── state.json                     │
  │   ├── chat-auth.db                   │
  │   └── admin.token                    │
  └──────────────────────────────────────┘
```

## Local Development

### Prerequisites

- Node.js 20+ (for the frontend)
- Rust 1.95+ (for the relay; 1.89 without its bridges)

### Frontend

```bash
cd apps/chat
npm install
npx vite dev          # Dev server at http://localhost:5173
npx vite build        # Production build to dist/
```

Environment variables (`.env` or `VITE_*`):
| Variable | Default | Description |
|----------|---------|-------------|
| `VITE_RELAY_URL` | `wss://relay.clasp.chat` | WebSocket relay URL |
| `VITE_AUTH_API_URL` | `https://relay.clasp.chat` | Auth HTTP API base URL |

### Relay

```bash
cd deploy/relay
cargo build --release
./target/release/clasp-relay \
  --ws-port 7330 \
  --auth-port 7350 \
  --auth-db chat-auth.db \
  --persist state.json \
  --app-config config/chat.json \
  --cors-origin "http://localhost:5173"
```

CLI arguments:
| Argument | Default | Description |
|----------|---------|-------------|
| `--ws-port` | 7330 | WebSocket server port |
| `--auth-port` | (off) | Auth HTTP server port; giving it turns authentication on |
| `--auth-db` | `relay-auth.db` | SQLite database for accounts and guest ids |
| `--persist` | (off) | State snapshot file |
| `--persist-interval` | 30 | Seconds between snapshots |
| `--app-config` | (none) | Scopes, write rules and visibility rules (`config/chat.json` for the chat app) |
| `--cors-origin` | (permissive) | Comma-separated allowed CORS origins for the auth API |

Every flag is in `clasp-relay --help` and the [relay CLI reference](../../../docs/reference/relay-cli.md).

### Docker Compose (Local)

```bash
cd deploy/chat
docker compose up
```

The `deploy/chat/docker-compose.yml` builds and runs both services:

```yaml
services:
  relay:
    build: ../relay
    ports:
      - "7330:7330"   # WebSocket
      - "7350:7350"   # Auth HTTP
      - "7360:7360"   # Health
    environment:
      RUST_LOG: info
    command: ["--ws-port", "7330", "--auth-port", "7350", "--health-port", "7360", "--health-host", "0.0.0.0",
              "--persist", "/data/state.json",
              "--app-config", "/etc/clasp/chat.json",
              "--auth-db", "/data/chat-auth.db"]
    volumes:
      - relay-data:/data

  chat:
    build: ../../apps/chat
    ports:
      - "80:80"
    depends_on:
      - relay

volumes:
  relay-data:
```

The chat image is built without build arguments, so it uses the default relay URLs (`relay.clasp.chat`). To use the local relay, give `VITE_RELAY_URL=ws://localhost:7330` and `VITE_AUTH_API_URL=http://localhost:7350` as `args` under `chat.build`, or run only the relay (`docker compose up relay`) and the frontend with `npx vite dev`.

## Production Deployment (DigitalOcean Droplet)

### Infrastructure

The production setup (`deploy/droplet/`, guide in its README) uses a DigitalOcean Droplet with:
- Ubuntu 22.04+
- Attached block storage volume (mounted at `/mnt/clasp_data`, `DATA_DIR` in `.env`)
- Caddy reverse proxy with automatic HTTPS
- Docker Compose orchestration

### Setup Script

`deploy/droplet/setup.sh` automates initial server provisioning:
1. Install Docker and Docker Compose
2. Format (if new) and mount the data volume
3. Create the relay's data directory, owned by uid 999 (the relay image's user)
4. Create `.env` from `.env.example`; then edit it and run `docker compose up -d`

### Docker Compose (Production)

`deploy/droplet/docker-compose.yml` (shortened):

```yaml
services:
  caddy:
    image: caddy:2.11.9-alpine@sha256:...
    ports:
      - "80:80"
      - "443:443"
      - "443:443/udp"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
      - caddy-config:/config
    environment:
      RELAY_DOMAIN: ${RELAY_DOMAIN}

  relay:
    image: ${RELAY_IMAGE:-ghcr.io/lumencanvas/clasp-relay:5.2.0}
    ports:
      - "1883:1883"   # MQTT, not proxied by Caddy
    command:
      - "--ws-port"
      - "7330"
      - "--auth-port"
      - "7350"
      - "--auth-db"
      - "/data/chat-auth.db"
      - "--trusted-proxy"
      - "172.29.0.10"   # Caddy's fixed address
      - "--health-port"
      - "7360"
      - "--health-host"
      - "0.0.0.0"
      - "--mqtt-port"
      - "1883"
      - "--allow-plaintext-mqtt"
      - "--persist"
      - "/data/state.json"
      - "--app-config"
      - "/etc/clasp/chat.json"
      - "--cors-origin"
      - "https://${RELAY_DOMAIN},https://clasp.chat"
      - "--admin-token"
      - "/data/admin.token"
      - "--name"
      - "${RELAY_DOMAIN}"
      - "--no-ttl"
    volumes:
      - ${DATA_DIR:-/mnt/clasp_data}/relay:/data
    # WebSocket and auth ports are not published: Caddy proxies them
```

### Caddyfile

```
{$RELAY_DOMAIN} {
	handle /auth/* {
		reverse_proxy relay:7350
	}

	handle {
		reverse_proxy relay:7330 {
			health_uri /healthz
			health_port 7360
			health_interval 10s
		}
	}
}
```

Caddy provides:
- Automatic Let's Encrypt TLS certificates
- HTTP -> HTTPS redirect
- WebSocket upgrade handling
- Health checks of the relay on `/healthz`

### DigitalOcean App Platform

`deploy/chat/digitalocean/app.yaml` runs the SPA, the relay and a small Caddy proxy (`/ws` and `/auth/*`) as one App Platform app. App Platform has no persistent disk, so accounts, rooms and messages are lost on every deploy and restart; use the droplet setup for anything to keep.

### Relay Dockerfile

`deploy/relay/Dockerfile` (shortened):

```dockerfile
FROM rust:1.95-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
RUN cargo build --release --features full

FROM debian:bookworm-slim
COPY --from=builder /app/target/release/clasp-relay /usr/local/bin/clasp-relay
COPY config /etc/clasp/
RUN groupadd -r -g 999 clasp && useradd -r -u 999 -g clasp -s /bin/false clasp && \
    mkdir -p /data && chown clasp:clasp /data
WORKDIR /data
USER clasp
ENTRYPOINT ["clasp-relay"]
CMD ["--ws-port", "7330", "--health-port", "7360", "--name", "relay.clasp.chat", "--app-config", "/etc/clasp/chat.json"]
```

Key security features:
- Multi-stage build (no compiler in runtime image)
- Runs as non-root `clasp` user (uid and gid 999: a host directory mounted at `/data` must be owned by them)
- Minimal base image (debian-slim)

## State Persistence

### Snapshot Mechanism

With `--persist`, the relay writes all params to disk:

```
Every --persist-interval seconds (default 30), and at shutdown:
  1. Serialize full state to JSON
  2. Write to state.json.tmp
  3. Atomic rename to state.json
```

On startup:
1. If `state.json` exists, load and restore all params. A file that does not parse is renamed to `state.json.corrupt-<unix seconds>` and the relay starts with no params
2. Clients connecting after a restart receive the restored state they may read in the SNAPSHOT after WELCOME

### SQLite Database

User accounts are stored in the `--auth-db` file (`/data/chat-auth.db` in the deployments above):

```sql
CREATE TABLE users (
    id TEXT PRIMARY KEY,              -- u-{timestamp}-{random}
    username TEXT UNIQUE NOT NULL,     -- unique whatever the case (checked on register)
    password_hash TEXT NOT NULL,       -- Argon2 hash
    created_at INTEGER NOT NULL       -- Unix timestamp
);

CREATE TABLE guests (
    id TEXT PRIMARY KEY,              -- guest id the relay issued
    secret_hash TEXT NOT NULL,         -- hash of the guest_secret
    last_seen INTEGER NOT NULL
);
```

### Data Volume Layout

```
/data/                    (or /mnt/clasp_data/relay/ on the droplet)
├── state.json            CLASP state snapshot (all params)
├── state.json.tmp        Temporary file during atomic write
├── chat-auth.db          SQLite user and guest database
└── admin.token           Admin token (--admin-token), droplet only
```

## Monitoring

The relay logs to stdout with configurable verbosity via `RUST_LOG` (`--verbose` sets `debug,clasp=trace`):

```bash
RUST_LOG=info     # Startup, auth events (register, login, guest), warnings
RUST_LOG=debug    # Also connections, disconnections and snapshot writes
RUST_LOG=trace    # Everything the relay and its crates log
```

Key events logged:
- Registrations, logins and guest joins (`info`)
- Rate limit hits on login (`warn`)
- WebSocket connections and disconnections (`debug`)
- State snapshot writes (`debug`), and failures to write them (`error`)
- CLASP message processing errors

## Running Tests

### Frontend Tests

```bash
cd apps/chat
npx vitest run              # Run all tests once
npx vitest                  # Watch mode
```

### Relay Tests

```bash
cd deploy/relay
cargo test                  # Run all tests
cargo test -- --nocapture   # With stdout output
```

Test coverage includes:
- Relay: auth endpoint happy paths and error cases, login rate limiting and delays, guest ids and secrets, username case, CORS configuration, the chat app config (room meta, kick and ban rules, visibility), persistence
- Frontend: E2E sessions and key exchange (`useCrypto`), password rooms, signing key rotation, admin and kick handling, storage
