# CLASP Relay: DigitalOcean Marketplace 1-Click App

Pre-built DigitalOcean Droplet image with the CLASP relay server, Caddy reverse proxy, and an interactive setup script. Users create a Droplet from the Marketplace, SSH in, and run `clasp-setup`, which asks a few questions and starts the relay.

## What's in the image

- Ubuntu 22.04 LTS
- Docker Engine + Compose plugin
- CLASP relay container image (pre-pulled)
- Caddy 2 container image (pre-pulled)
- `clasp-setup` interactive configuration script
- UFW firewall (SSH, HTTP/S, MQTT, OSC)
- Host network tuning in `/etc/sysctl.d/99-clasp.conf` (`net.core.somaxconn`, socket buffer caps, connection tracking table); the generated Compose file raises the relay's `nofile` limit

## First-boot experience

```
ssh root@<droplet-ip>

  ================================================================
   CLASP Relay
   Real-time infrastructure for connected devices
  ================================================================

   Get started:    clasp-setup
   Documentation:  https://docs.clasp.to
   Source:         https://github.com/lumencanvas/clasp

   Status: NOT CONFIGURED
   Run:    clasp-setup
```

Running `clasp-setup` prompts for:

1. Deployment profile (Standard / Full / IoT / Creative / Minimal)
2. Domain name, Let's Encrypt email and server name
3. Token lifetime and CORS origins
4. Optional features (MQTT, OSC, snapshots, journal, capability tokens, entity registry, rules engine, LensVM, app config, federation)
5. Advanced settings, if you want them (sessions, TTLs, QUIC, health, metrics, rendezvous, ports, logging)

The script generates `/opt/clasp/docker-compose.yml` and `/opt/clasp/Caddyfile`, starts the containers, and prints the connection URL and admin token.

## Deployment profiles

| Profile | Features |
|---------|----------|
| **Standard** | WebSocket + Caddy TLS + auth + persistence |
| **Full** | Standard + MQTT bridge + OSC bridge + SQLite journal + rules engine + entity registry + capability tokens + metrics |
| **IoT / Sensors** | Standard + MQTT bridge + SQLite journal + rules engine |
| **Creative / Live** | Standard + MQTT bridge + OSC bridge + shorter TTLs (params 300 s, signals 60 s) |
| **Minimal** | WebSocket only: no TLS, no auth, no health port, no TTLs (testing or behind another proxy) |

With auth on, MQTT clients must send a CLASP token as their MQTT password and are held to its scopes; anonymous MQTT clients are refused. MQTT is served over TLS (`--mqtt-tls`) only when QUIC is set up with a certificate; otherwise `clasp-setup` asks before serving it in the clear (`--allow-plaintext-mqtt`). OSC has no authentication, so on an authenticated relay the script serves it only if you agree (`--allow-unauthenticated-osc`). Without an app config, the script turns off guest access and registration (`--no-guest --no-register`).

## Building the image

Prerequisites: [Packer](https://www.packer.io/) 1.9+ and a DigitalOcean API token.

```bash
export DIGITALOCEAN_TOKEN="your-api-token"

cd deploy/marketplace/digitalocean
packer init .
packer build template.pkr.hcl
```

This creates a snapshot in your DO account. The snapshot is replicated to all specified regions.

`relay_version` only picks the relay image pulled into the snapshot. The relay runs the image named by `RELAY_IMAGE` in `files/clasp-setup`, so keep the two the same.

Override defaults:

```bash
packer build \
  -var "relay_version=5.1.0" \
  -var "region=fra1" \
  template.pkr.hcl
```

## Submitting to the Marketplace

1. Build the image with Packer
2. Test by creating a Droplet from the snapshot
3. SSH in and run `clasp-setup` to verify the full flow
4. Submit at https://marketplace.digitalocean.com/vendors
5. Provide the snapshot ID and the listing metadata below

### Listing metadata

- **Name:** CLASP Relay
- **Summary:** Real-time infrastructure for connected devices. State sync, protocol bridging, E2E encryption, and automation in one server.
- **Category:** Developer Tools
- **Minimum Droplet:** Basic, 1 vCPU, 1 GB RAM ($6/mo)
- **Recommended Droplet:** Basic, 1 vCPU, 2 GB RAM ($12/mo)
- **Support URL:** https://github.com/lumencanvas/clasp/issues
- **Documentation URL:** https://docs.clasp.to/deployment/docker

## Ports

| Port | Protocol | Purpose |
|------|----------|---------|
| 22 | TCP | SSH |
| 80 | TCP | HTTP (Caddy redirect to HTTPS) |
| 443 | TCP/UDP | HTTPS + HTTP/3 (Caddy TLS termination) |
| 1883 | TCP | MQTT bridge (optional; Full, IoT and Creative profiles) |
| 8000 | UDP | OSC bridge (optional; Full and Creative profiles) |
| 4433 | UDP | QUIC (optional, advanced settings) |

With TLS, ports 7330 (WebSocket) and 7350 (auth) stay inside Docker and Caddy proxies them; Caddy probes 7360 (health). The admin API (7351) and metrics (9090) are published on the Droplet's loopback only. Without TLS (Minimal), 7330 and 7350 are published directly and 7360 on loopback.

## File layout on the Droplet

```
/usr/local/bin/clasp-setup          # Interactive setup script
/opt/clasp/
  docker-compose.yml                # Generated by clasp-setup
  Caddyfile                         # Generated by clasp-setup
  docker-compose.yml.tpl            # Template (reference)
  Caddyfile.tpl                     # Template (reference)
/var/lib/clasp/
  admin.token                       # Admin CPSK token
  auth.db                           # User auth database
  state.json                        # State snapshots
  rules.json                        # Rules engine config (if enabled)
  journal.db                        # SQLite journal (if enabled)
  registry.db                       # Entity registry (if enabled)
  app-config.json                   # App config (if enabled)
  lenses.json                       # LensVM config (if enabled)
  certs/                            # TLS certificate and key for QUIC
/var/lib/digitalocean/
  application.info                  # Marketplace metadata
/etc/update-motd.d/
  99-one-click                      # SSH login banner
```

## Updating the relay

The compose file names one release (`clasp-relay:5.1.0`), so `docker compose pull` fetches the same version again. To move to another release, back up `/var/lib/clasp`, then do one of these:

- Change the tag on the `image:` line of the relay in `/opt/clasp/docker-compose.yml` and apply it:

  ```bash
  docker compose -f /opt/clasp/docker-compose.yml up -d relay
  ```

- Install the `clasp-setup` of the new release (`https://raw.githubusercontent.com/lumencanvas/clasp/v<version>/deploy/marketplace/digitalocean/files/clasp-setup`) and run it. It asks every question again and writes both files anew. Do this when the release notes say flags changed, as from 4.x to 5.0.

See [Operations](../../../docs/deployment/operations.md) for backups and rollback, and [Upgrading to 5.0](../../../docs/reference/upgrading-to-5.0.md) for 4.x installs, which run `:latest`.
