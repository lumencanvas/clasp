---
title: Operations
description: Runbook for a running relay, with backups, health checks, alerts, upgrades and rollback
order: 9
---

# Operations

What to do with a relay once it runs: back it up, watch it, upgrade it, and go back if an upgrade fails. The examples use two layouts:

| | Marketplace install | `deploy/droplet` |
|---|---|---|
| Compose folder | `/opt/clasp` | `/opt/clasp/deploy/droplet` |
| Data folder on the host | `/var/lib/clasp` | `/mnt/clasp_data/relay` |
| Account database | `auth.db` | `chat-auth.db` |

Run the `docker compose` commands in the compose folder. For a systemd install, use `systemctl stop clasp-relay` and `systemctl start clasp-relay` instead.

## What to Keep

| What | Flag | If you lose it |
|---|---|---|
| Account database | `--auth-db` | Every user has to register again and gets a new user id |
| State snapshot | `--persist` | Params are gone until clients write them again |
| Journal | `--journal` | History for REPLAY is gone, and params if there is no snapshot |
| Entity registry | `--registry-db` | Every device has to be registered again |
| Admin token | `--admin-token` | The relay writes a new one; scripts that use the old one stop working |
| Token signing key | `--token-signing-key` | Every signed token stops working, and a new key has to go to every relay |
| Capability root key | not on the relay | No new capability tokens for that trust anchor. Keep it offline |
| App config, rules, lenses, certificates | `--app-config`, `--rules`, `--lenses`, `--cert`, `--key` | The relay does not start, or starts with other access rules |
| Compose file, Caddyfile, `.env` | | You have to work out the flags again |

Not in any backup, because they exist only in memory: login and guest tokens (`cpsk_`), sessions, and, on a single relay, the `--replay-pattern` event log. After a restart users log in again.

With `--state-backend kv` the params are in NATS, and with `defra` in DefraDB. Back up those servers with their own tools.

## Back Up

A backup holds password hashes and keys. Keep it readable by root only, and encrypt it before it leaves the machine.

**With the relay stopped.** The simplest backup, and the one to take before an upgrade. On SIGTERM the relay writes a last snapshot, so nothing is missing. `-t 45` gives it time to drain: Docker otherwise kills it after 10 seconds, and the relay may take up to `--drain-timeout` (30 s) when sessions are slow to close.

```bash
umask 077
docker compose stop -t 45 relay
tar -C /var/lib -czf /root/clasp-data-$(date +%F).tgz clasp       # data folder
tar -C /opt -czf /root/clasp-conf-$(date +%F).tgz clasp            # compose file, Caddyfile
docker compose start relay
```

**With the relay running.** The databases are SQLite, and copying one while it is written can give a broken copy. Use SQLite's own backup (`apt install sqlite3`). The snapshot file is replaced in one step, so a plain copy of it is safe:

```bash
umask 077
D=/var/lib/clasp; B=/root/clasp-$(date +%F-%H%M); mkdir -p "$B"
for db in "$D"/*.db; do sqlite3 "$db" ".backup '$B/$(basename "$db")'"; done
cp -p "$D"/state.json "$D"/admin.token "$B"/
```

Copy your app config, rules, lenses and signing key as well if they are not in version control or a secret store. The snapshot is at most `--persist-interval` seconds old (30 by default).

For a named Docker volume, find its folder with `docker volume inspect --format '{{.Mountpoint}}' clasp-data`.

## Restore

```bash
docker compose stop -t 45 relay
mv /var/lib/clasp /var/lib/clasp.old
tar -C /var/lib -xzf /root/clasp-data-2026-12-18.tgz
chown -R 999:999 /var/lib/clasp                  # the relay's user in the image
docker compose start relay
docker compose logs relay | grep -i "restored\|recovered"
```

Three rules:

- Restore everything from one backup. With both a journal and a snapshot, a param in the journal wins over the snapshot, so a newer journal next to an older snapshot brings the newer values back.
- Do not leave `-wal` or `-shm` files of the old databases next to restored ones. Moving the whole folder away, as above, takes care of that.
- The relay must be stopped while you swap files. A running one writes its own state over the restored snapshot.

Try a restore on another machine once before you need it.

**A damaged snapshot.** If the `--persist` file does not parse, the relay renames it to `<file>.corrupt-<unix seconds>`, logs an error and starts with no params from it. Look for that name if params are missing after a restart. To use a backup, stop the relay, put the good file in place and start it.

## Health Checks

Give the relay `--health-port 7360`:

| Path | 200 means | Use it for |
|---|---|---|
| `/healthz` | The process runs | Restarting a dead process |
| `/readyz` | It accepts clients; 503 before that and during shutdown | Load balancers |

The port listens on 127.0.0.1. A probe from another container or machine needs `--health-host 0.0.0.0`; do not open the port to the internet.

The WebSocket port also answers a plain HTTP GET with 200. With `--ws-tls`, an HTTPS GET on it gets an empty reply, so a load balancer that probes over HTTPS takes a healthy relay out of service. Use the health port.

From outside, check what clients use: a WebSocket connection to your domain, and the expiry date of its certificate.

## Metrics and Alerts

`--metrics-port 9090` serves Prometheus metrics at `/metrics`, on 127.0.0.1 unless `--metrics-host` says otherwise. All names are in [Metrics](../reference/metrics.md).

The thresholds below are **starting points**, not measured limits. Watch your relay for a week and adjust them.

| Alert | Expression or source | Start with |
|---|---|---|
| Relay not ready | `/readyz` | Not 200 for 1 minute |
| Restarting | Container or unit restart count | More than 2 in 15 minutes |
| Near the session limit | `clasp_sessions_active` | Over 80% of `--max-sessions` (1000 by default) for 5 minutes |
| Messages lost to slow clients | `sum(rate(clasp_signal_drops_total[5m])) by (type)` | Above 0 for 10 minutes |
| Slow clients disconnected | `increase(clasp_slow_consumer_disconnects_total[15m])` | Above 0 |
| Slow handling | `histogram_quantile(0.99, sum by (le) (rate(clasp_message_latency_seconds_bucket[5m])))` | Over 0.1 s for 10 minutes |
| Errors to clients | `sum(rate(clasp_errors_total[5m])) by (code)` | Several times the normal rate |
| Handshakes failing | `sum(rate(clasp_ws_handshakes_total{outcome=~"timeout\|failed\|tls_failed"}[5m]))` | Several times the normal rate |
| Near the param limit | `clasp_state_params_active` | Over 80% of `--max-params` (100,000 by default); past it params are evicted |
| Memory | Host | Over 85% for 10 minutes |
| CPU | Host | Over 80% for 10 minutes |
| Disk | Host, the data folder and Docker's log folder | Over 80% |
| Certificate | Outside probe | Less than 14 days left |

In a [cluster](cluster.md), also:

| Alert | Expression | Start with |
|---|---|---|
| Cut off from NATS | `clasp_bus_connected` | 0 for 30 seconds |
| A pod is missing | `clasp_bus_peers` | Below the number of pods minus one for 1 minute |
| A pod is not keeping up | `increase(clasp_bus_slow_consumer_events_total[5m])` | Above 0 |
| Signals not sent to other pods | `increase(clasp_bus_dropped_publishes_total[5m])` | Above 0 |
| Param store failing | `rate(clasp_param_kv_total{result="error"}[5m])` | Above 0 for 1 minute |

## Logs

`RUST_LOG=info` is right for production, and `LOG_FORMAT=json` for a log collector. Connects and disconnects are logged at `debug`; for a short look at them use `RUST_LOG=info,clasp_router=debug`.

```bash
docker compose logs -f --since 10m relay
journalctl -u clasp-relay -f
```

Docker keeps container logs without limit by default. Cap them in `/etc/docker/daemon.json`, restart Docker, and recreate the containers with `docker compose up -d --force-recreate`:

```json
{ "log-driver": "json-file", "log-opts": { "max-size": "50m", "max-file": "5" } }
```

Lines worth an alert or a search:

| Text | Meaning |
|---|---|
| `is not keeping up` | A client reads too slowly and lost messages |
| `does not parse` | The snapshot file was damaged and set aside |
| `Failed to write snapshot` | The disk is full or the folder is not writable |
| `Drain timeout` | Sessions were still open when the relay stopped |

## Upgrade

1. Read the release notes for changed flags. From 4.x, follow [Upgrading to 5.0](../reference/upgrading-to-5.0.md#upgrade-a-relay-step-by-step) instead of this list.
2. Write down what runs now: `docker compose images relay`, and the digest from `docker image inspect --format '{{index .RepoDigests 0}}' <image>`. Rolling back needs it.
3. Back up with the relay stopped.
4. Change the image to the new version. Name a version or digest, never `:latest`. The tag is on the relay's `image:` line; in `deploy/droplet`, a `RELAY_IMAGE` in `.env` wins over it. `docker compose pull` on an unchanged tag, and `up --build`, do not change the version.
5. Check the signature (optional, needs [cosign](https://docs.sigstore.dev/)):

   ```bash
   cosign verify \
     --certificate-identity-regexp 'github.com/lumencanvas/clasp/' \
     --certificate-oidc-issuer https://token.actions.githubusercontent.com \
     ghcr.io/lumencanvas/clasp-relay:5.1.0
   ```

6. `docker compose up -d`. Clients are disconnected and reconnect by themselves. Users with a `cpsk_` token log in again.
7. Verify:

   ```bash
   docker compose ps
   docker compose images relay
   docker compose logs --since 5m relay
   ```

   Then log in, write a value and read it back with a real client, and check that params from before the upgrade are there.

In a cluster, upgrade one pod at a time and wait for `/readyz` and the expected `clasp_bus_peers` before the next.

## Roll Back

1. Save the logs of the failed version: `docker compose logs relay > /root/failed-upgrade.log`.
2. Stop it: `docker compose down -t 45`, with the **new** compose file still in place.
3. Put back the old compose file and the old image, by the digest you wrote down.
4. Restore the data folder from the backup you took before the upgrade. Do not start an old version on files a newer one has written.
5. `docker compose up -d`, and verify as after an upgrade.

Everything written since that backup is lost: accounts, params and journal entries. Keep the newer data folder until you are sure you do not need it.

**The rollback from 5.0 to 4.5 has not been rehearsed.** The steps above are what we expect to work, because they put back the exact files and image that ran before. Try them on a copy of your server before you upgrade a relay you cannot afford to lose.

## Next Steps

- [Production Checklist](production-checklist.md): what to set before going live
- [Console](console.md): a web UI for clients, values, live signals and settings
- [Metrics](../reference/metrics.md): every metric
- [Persistence](../server/persistence.md): what snapshots and the journal hold
- [Capacity and Sizing](capacity.md): when to get a bigger server
