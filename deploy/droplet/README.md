# CLASP Relay: Droplet Deployment

Deploys the CLASP relay server on a DigitalOcean Droplet with:

- **Caddy** for automatic HTTPS (Let's Encrypt)
- **Block storage volume** for persistent user data (auth database)
- **Docker Compose** for orchestration

## What's in the box

| Container | Purpose |
|-----------|---------|
| `caddy` | Reverse proxy, auto HTTPS termination |
| `relay` | CLASP multi-protocol relay + HTTP auth API (uses `chat.json` for app-specific rules) |

The relay exposes these ports:
- **7330**: WebSocket (CLASP protocol, proxied through Caddy with TLS)
- **7350**: HTTP auth API (`/auth/register`, `/auth/login`, proxied through Caddy)
- **1883**: MQTT (exposed directly, raw TCP)
- **7360**: health (`/healthz`, `/readyz`), probed by Caddy inside the compose network

Caddy routes 7330 and 7350 through a single HTTPS domain.

Auth is on, so MQTT clients on port 1883 must send a CLASP token as their MQTT password and are held to its scopes; anonymous MQTT clients are refused. Port 1883 has no TLS, so the token crosses the network in the clear; the compose file says so with `--allow-plaintext-mqtt`. To serve MQTT over TLS instead, give the relay `--mqtt-tls` with `--cert` and `--key` and drop that flag. OSC is not served: it has no authentication, and an authenticated relay given `--osc-port` serves it to anyone who reaches the port (with a warning unless `--allow-unauthenticated-osc`).

## Prerequisites

- A DigitalOcean account
- A domain with DNS you can control (e.g. `relay.example.com`)

## Deploy steps

### 1. Create the Droplet

In the DO console:
- **Image**: Ubuntu 22.04+
- **Size**: Basic, 1GB RAM ($6/mo) is enough
- **Region**: wherever your users are
- **Add SSH key** for access

### 2. Create and attach a Block Storage Volume

In the DO console under **Volumes**:
- **Name**: `clasp_data` (or whatever you want, the setup script takes it as an argument)
- **Size**: 1GB is plenty (auth DB is tiny)
- **Attach to**: your Droplet

This volume persists your user database across container rebuilds and Droplet recreations.

### 3. Point DNS

Create an A record pointing your relay domain to the Droplet's IP:

```
A  relay.example.com  <droplet-ip>
```

### 4. Clone and run setup

SSH into the Droplet:

```bash
ssh root@<droplet-ip>

git clone <your-repo-url> /opt/clasp
cd /opt/clasp/deploy/droplet

# Pass your volume name if not "clasp_data"
bash setup.sh clasp_data
```

The setup script:
- Installs Docker + Compose
- Formats the block storage volume if it has no filesystem, and mounts it (without the volume it falls back to a plain directory at `/mnt/<volume-name>`)
- Adds it to `/etc/fstab` so it survives reboots
- Creates the data directory `relay/` on it, owned by uid and gid 999 (the relay image's user)
- Copies `.env.example` to `.env` if there is no `.env` yet

### 5. Configure .env

```bash
nano .env
```

Set your relay domain:

```env
RELAY_DOMAIN=relay.example.com
DATA_DIR=/mnt/clasp_data
```

`RELAY_IMAGE` is optional. When it is set it wins over the image tag in `docker-compose.yml`; the deploy workflow sets it to the digest it built. An `ACME_EMAIL` line from an older `.env` is not used and can go.

### 6. Start

```bash
docker compose up -d
```

Caddy gets an HTTPS certificate from Let's Encrypt on the first request and renews it, with no cert files or cron jobs, as long as:
- Port 80 and 443 are open (DO firewall)
- DNS points at the Droplet

Check logs:
```bash
docker compose logs -f
```

## HTTPS / Let's Encrypt

Caddy handles everything automatically:
- Provisions certs on first request via ACME (Let's Encrypt)
- Renews before expiry (no cron needed)
- Redirects HTTP to HTTPS
- HTTP/2 and HTTP/3 (QUIC) enabled by default

**Requirements**: ports 80 + 443 open, DNS A record pointing at the Droplet.

## Persistent data

The auth database is stored on the block storage volume at:

```
/mnt/clasp_data/relay/chat-auth.db
```

The compose file passes `--auth-db /data/chat-auth.db` and `--app-config /etc/clasp/chat.json` to the relay. The app config is baked into the Docker image; the auth database lives on the volume.

This file contains registered usernames and Argon2 password hashes. It survives:
- Recreated containers and new relay images
- Docker volume pruning (it's a bind mount, not a Docker volume)
- Droplet power cycles

It also survives Droplet destruction as long as you don't delete the DO volume: you can detach it and reattach to a new Droplet.

CLASP params (rooms, messages, presence) live in relay memory and are written to `/mnt/clasp_data/relay/state.json` every 30 seconds and when the relay stops (`--persist /data/state.json`). A restart loads them again; a crash loses at most the last 30 seconds. With `--no-ttl` they do not expire.

Login and guest tokens are not stored: after a restart, users log in again. The admin token is in `/mnt/clasp_data/relay/admin.token`.

## Updating

The compose file names a released image by its tag, so an update is a new tag, not a build. Back up `/mnt/clasp_data/relay` first (see [Operations](../../docs/deployment/operations.md)).

```bash
cd /opt/clasp
git fetch --tags
git checkout v<version>               # the compose file of that release names its tag
cd deploy/droplet
grep RELAY_IMAGE .env                 # if set, it wins over the tag: change or remove it
docker compose pull relay
docker compose up -d
docker compose images relay           # check what runs
```

Coming from 4.x, follow [Upgrading to 5.0](../../docs/reference/upgrading-to-5.0.md#upgrade-a-relay-step-by-step) instead: the first start needs `docker compose down` before the new compose file, and the data folder needs a new owner.

## Many clients

The compose file raises the file-descriptor limit. `--max-sessions` still caps the relay at 1000 clients, and a 1 GB droplet runs out of connection tracking entries near 4000 clients behind Caddy. See [Capacity and Sizing](../../docs/deployment/capacity.md) and [Scaling and Tuning](../../docs/deployment/scaling.md) before you expect more.

## Firewall

If using the DO cloud firewall, allow:
- **80/tcp**: HTTP (needed for Let's Encrypt ACME challenge)
- **443/tcp**: HTTPS (WebSocket + auth API)
- **443/udp**: HTTP/3 (optional)
- **1883/tcp**: MQTT (bridge protocol)
- **22/tcp**: SSH
