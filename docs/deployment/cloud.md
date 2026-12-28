---
title: Cloud Deployment
description: Deploy CLASP relay to cloud providers
order: 5
---

# Cloud Deployment

This guide walks through deploying a CLASP relay to DigitalOcean. The approach adapts to any cloud provider that supports Docker or has a Rust build toolchain.

## DigitalOcean Droplet

A single droplet is sufficient for most CLASP deployments. [Capacity and Sizing](capacity.md) has measured figures per droplet size.

### 1. Create the Droplet

Create an Ubuntu 22.04 droplet with at least 1GB RAM. Enable the firewall and add your SSH key.

```bash
doctl compute droplet create clasp-relay \
  --image ubuntu-22-04-x64 \
  --size s-1vcpu-1gb \
  --region nyc1 \
  --ssh-keys <your-key-id>
```

### 2. Install Dependencies

SSH into the droplet and install Rust:

```bash
ssh root@<droplet-ip>

apt update && apt install -y build-essential pkg-config libssl-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source ~/.cargo/env
```

### 3. Build the Relay

Clone the repository and build:

```bash
git clone https://github.com/lumencanvas/clasp.git
cd clasp/deploy/relay
cargo build --release --features full
cp target/release/clasp-relay /usr/local/bin/
```

The relay needs Rust 1.89 or later, and 1.95 with the `bridges` or `full` feature (rustup installs the current stable release).

Alternatively, install the published release from crates.io. It does not include changes that are in the repository but not yet published:

```bash
cargo install clasp-relay --features full
```

### 4. Create a Systemd Service

Create a user for the relay, its data directory and the configuration directory:

```bash
useradd --system --user-group --home-dir /var/lib/clasp --shell /usr/sbin/nologin clasp
install -d -o clasp -g clasp -m 0700 /var/lib/clasp
install -d -m 0755 /etc/clasp
```

Put your app config in `/etc/clasp/app.json`, readable by the `clasp` user.

Write the service file to `/etc/systemd/system/clasp-relay.service`:

```ini
[Unit]
Description=CLASP Relay Server
After=network.target

[Service]
Type=simple
User=clasp
Group=clasp
WorkingDirectory=/var/lib/clasp
ExecStart=/usr/local/bin/clasp-relay \
  --host 127.0.0.1 \
  --auth-port 7350 \
  --auth-db /var/lib/clasp/auth.db \
  --app-config /etc/clasp/app.json \
  --cors-origin https://app.yourdomain.com \
  --trusted-proxy 127.0.0.1 \
  --admin-token /var/lib/clasp/admin.token \
  --health-port 7360 \
  --journal /var/lib/clasp/journal.db \
  --persist /var/lib/clasp/state.json \
  --persist-interval 30 \
  --param-ttl 3600 \
  --max-sessions 500
Environment=RUST_LOG=info
Environment=LOG_FORMAT=json
LimitNOFILE=1048576
Restart=always
RestartSec=5
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/var/lib/clasp

[Install]
WantedBy=multi-user.target
```

What the less obvious lines do:

- `--host 127.0.0.1`: the relay and its auth API listen for Caddy on the same machine only.
- `--auth-db`: without it, accounts go to `relay-auth.db` in the working directory.
- `--trusted-proxy 127.0.0.1`: every request comes from Caddy, so the auth rate limits count the client Caddy names instead of counting everyone as one.
- `--health-port 7360`: `/healthz` and `/readyz` on 127.0.0.1.

`--app-config` sets the scope templates for the tokens `--auth-port` issues; without one, guest and registered tokens grant `read:/**` and `write:/**` (the 4.5 default, with a warning) unless `--no-guest` and `--no-register` turn off the endpoints that give tokens to anyone. See [App Config](../server/app-config.md). `LimitNOFILE` raises the file-descriptor limit so connections are not capped near 1000; see [Scaling and Tuning](scaling.md) for the host sysctls.

Enable the service. On first start the relay writes a new admin token to `/var/lib/clasp/admin.token`, readable by its own user only. Let it do that: a token has to start with `cpsk_`, and with a file that holds anything else the relay runs without an admin token and says so in its log.

```bash
systemctl daemon-reload
systemctl enable clasp-relay
systemctl start clasp-relay
```

Check status:

```bash
systemctl status clasp-relay
journalctl -u clasp-relay -f
curl http://127.0.0.1:7360/readyz
```

### 5. Configure TLS with Caddy

Install Caddy for automatic TLS via Let's Encrypt:

```bash
apt install -y debian-keyring debian-archive-keyring apt-transport-https
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' | tee /etc/apt/sources.list.d/caddy-stable.list
apt update && apt install caddy
```

Write the Caddyfile to `/etc/caddy/Caddyfile`:

```
relay.yourdomain.com {
    reverse_proxy 127.0.0.1:7330
}

auth.yourdomain.com {
    reverse_proxy 127.0.0.1:7350
}
```

Restart Caddy:

```bash
systemctl restart caddy
```

Caddy automatically provisions and renews TLS certificates.

### 6. DNS

Create A records pointing to the droplet IP:

| Type | Name    | Value          |
| ---- | ------- | -------------- |
| A    | relay   | `<droplet-ip>` |
| A    | auth    | `<droplet-ip>` |

### 7. Firewall

Allow HTTP and HTTPS for Caddy. The relay listens on 127.0.0.1, so its ports are closed to the network anyway; the deny rules keep them so if you change `--host`:

```bash
ufw allow 22/tcp
ufw allow 80/tcp
ufw allow 443/tcp
ufw deny 7330/tcp
ufw deny 7350/tcp
ufw enable
```

Clients connect via `wss://relay.yourdomain.com`: Caddy handles TLS and proxies to the relay.

## DigitalOcean App Platform

For a managed deployment without server administration, use App Platform with the relay Dockerfile:

```bash
doctl apps create --spec deploy/relay/digitalocean/app.yaml
```

App Platform handles TLS and container management. The spec builds `deploy/relay/Dockerfile` from the `main` branch and probes `/healthz` on the WebSocket port, which answers a plain HTTP request with 200. The relay takes its options as flags, not environment variables (only a few, such as `NATS_URL` and `POD_ID`, also come from the environment), so change the Dockerfile's `CMD` to change them. Run one instance: several instances act as one relay only when they share a NATS server (see [Running a Cluster](cluster.md)), and without it each instance is a separate relay with its own state and clients. The Dockerfile builds from crates published on crates.io, so App Platform deploys the published release, not unpublished repository changes.

## Other Providers

The relay runs on any host with Docker or a Rust toolchain. Key requirements for any provider:

- **Persistent storage**: the journal, auth database, and state snapshots must survive restarts. Use a persistent volume or managed database.
- **TLS termination**: via a reverse proxy (Caddy, nginx, cloud load balancer), or in the relay with `--ws-tls --cert cert.pem --key key.pem`, which serves `wss://` on `--ws-port` itself. A load balancer in front of such a port must not probe it over HTTPS (it gets an empty reply); point it at `--health-port` over HTTP (see [TLS Setup](../auth/tls.md#health-probes-with---ws-tls)). The relay does not obtain certificates (use certbot or acme.sh); it picks up a renewed one within a minute, without a restart. Per idle connection, TLS in the relay costs about 9 KB of memory against 110 to 230 KB through Caddy.
- **WebSocket support**: load balancers and reverse proxies must support WebSocket upgrades. Most do by default, but verify connection upgrade headers are forwarded.
- **Sticky sessions**: not required. A single relay process receives every connection. Several relays behind one load balancer need a shared NATS server to act as one relay; see [Running a Cluster](cluster.md).

**AWS:** Use ECS with Fargate and an ALB. Mount an EFS volume for persistence. The ALB handles TLS and WebSocket upgrades.

**Fly.io:** Deploy via Dockerfile. Fly supports persistent volumes and automatic TLS.

**Bare metal:** Build with `cargo build --release --features full` (Rust 1.89 or later), run behind Caddy or nginx, use systemd for process management.

## Next Steps

- [Production Checklist](production-checklist.md): verify your cloud deployment
- [Operations](operations.md): backups, monitoring, upgrades
- [TLS setup](../auth/tls.md): detailed TLS configuration
