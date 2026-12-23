---
title: Scaling and Tuning
description: Host tuning and backpressure behavior for high-connection relay deployments
order: 8
---

# Scaling and Tuning

A tuned relay holds 25,000 WebSocket clients on a 1 GB droplet and about 17 KB per idle client in all; [Capacity and Sizing](capacity.md) has the measured figures per server size. Past one server, run several relays as a [cluster](cluster.md). The binary alone does not get you there. An untuned host caps out near 1000 connections on file descriptors regardless of the code, so state these tuning assumptions next to any capacity figure you publish.

The [DigitalOcean 1-Click Deploy](digitalocean-marketplace.md) image and the `bootstrap.sh` installer apply the file-descriptor limit and the host sysctls below for you, but leave `--max-sessions` at 1000 unless you change it in the advanced settings. Apply them by hand on any other host.

## Session limit

`--max-sessions` is 1000 by default. Past it new connections are refused, so raise it (or set 0 for no limit) before tuning anything else.

## File descriptors (the first host ceiling)

Every connection consumes a file descriptor. The default soft limit, often 1024, caps you near 1000 connections.

| Target          | Setting                                                  |
| --------------- | -------------------------------------------------------- |
| systemd unit    | `LimitNOFILE=1048576`                                    |
| Shell           | `ulimit -n 1048576`                                      |
| Docker Compose  | `ulimits: { nofile: { soft: 1048576, hard: 1048576 } }`  |

A container's limit is set at run time, not in the image. The 1-Click Deploy's Compose file sets `nofile`; with plain `docker run`, pass `--ulimit nofile=1048576:1048576`.

## Listen backlog

Raise `net.core.somaxconn` to meet or exceed your expected accept burst so the listen backlog is not the bottleneck during connection storms. Connection churn, not idle count, is the real CPU cost at scale.

## Socket buffers (the dominant per-connection memory cost)

Per-socket send and receive buffers dominate memory at scale, so this trades RAM for connection count. For many small-message connections, size them down rather than up: `net.core.rmem_max`, `net.core.wmem_max`, `net.ipv4.tcp_rmem`, and `net.ipv4.tcp_wmem`.

## Conntrack (behind Docker, NAT or a stateful firewall)

Docker's published ports and firewalls such as ufw track every connection, and the kernel sizes the table by memory: 8192 entries on a 1 GB machine. A client behind Caddy in Docker takes two, so such a host stops accepting new connections at about 4000 clients, with `nf_conntrack: table full` in the kernel log. Raise `net.netfilter.nf_conntrack_max` (131072 entries cost at most about 40 MB) and load the module at boot, or the setting does not apply:

```bash
echo nf_conntrack > /etc/modules-load.d/clasp-conntrack.conf
modprobe nf_conntrack
```

Without conntrack in the path this is a non-issue. A server accepting inbound on one port is not ephemeral-port-limited by connection count. The roughly 64K limit is per client-IP and server-port pair, not per server.

## Host sysctl example

Drop this into `/etc/sysctl.d/99-clasp.conf` and apply it with `sysctl --system`:

```
net.core.somaxconn = 4096
net.core.rmem_max = 262144
net.core.wmem_max = 262144
# with Docker or a firewall
net.netfilter.nf_conntrack_max = 131072
```

## Backpressure and limits

The relay applies per-connection backpressure so one slow consumer cannot stall the others. What changed from 4.x is under [Upgrade behavior changes](#upgrade-behavior-changes).

- **Message size.** WebSocket messages are bounded at one CLASP frame, 65,547 bytes. The relay binary has no flag for this; only code that embeds the router and builds its own `WebSocketServer` with a `WebSocketConfig` can change it. An oversized message is rejected with a defined error and the connection is closed, not silently dropped.
- **Outbound queue and drop policy.** Each connection has a bounded outbound queue (256 messages or 1 MiB by default, whichever fills first; `--max-queued-messages` and `--max-queued-bytes` set them for WebSocket clients). When it fills, behavior depends on signal type:
  - Parameters coalesce to their latest value per address. You never lose the current value, only superseded intermediates.
  - Streams, gestures, and timelines drop the oldest queued message to keep the real-time tail.
  - Events are never silently coalesced. An event that does not fit is refused and counted, and the client is told with ERROR 503; a persistently slow event consumer is disconnected with a 503 reason so it reconnects and resyncs rather than leaking events. A client that takes bursts from many publishers (a collector) can lose events this way at the default bound: a burst of more than 256 small events to one client fills it. Raise `--max-queued-messages`, and `--max-queued-bytes` with it, for such clients.
- **Stalled peers.** Replies and snapshots are never dropped, but once 8 MiB is queued for one connection, or a write makes no progress for 30 s, the connection is closed. A WebSocket upgrade must finish within 10 s.
- **Low latency.** `TCP_NODELAY` is set on all connections.
- **Graceful shutdown.** On stop the relay stops accepting and closes connections cleanly, draining queued writes. See `--drain-timeout` on the [Relay Server](relay.md) page.

## Upgrade behavior changes

Three backpressure defaults changed and are worth noting when upgrading an existing deployment:

- The WebSocket message limit is one CLASP frame, 65,547 bytes (16 MiB in 4.x, the unbounded library default before that). No valid CLASP message is larger.
- A connection that has 8 MiB queued, or whose writes make no progress for 30 s, is closed (5.0). Before, replies queued without bound and a stalled write waited forever.
- A consumer that drops a sustained flood of events is now disconnected with a reason rather than left to leak events indefinitely. A bursty-but-not-sustained consumer reaches the drop policy sooner than it did with the old 1000-slot buffer; the current parameter value and the real-time tail are always preserved.

## Next Steps

- [Capacity and Sizing](capacity.md): measured clients and messages per server size
- [Running a Cluster](cluster.md): add capacity with more relay processes
- [Relay Server](relay.md): configuration flags and graceful shutdown
- [Production Checklist](production-checklist.md): verify your deployment
- [DigitalOcean 1-Click Deploy](digitalocean-marketplace.md): pre-tuned image
