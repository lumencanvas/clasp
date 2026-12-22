---
title: Capacity and Sizing
description: How many connections and messages one relay handles on a given server, measured on DigitalOcean droplets
order: 7
---

# Capacity and Sizing

How big a server one relay needs, from measurements on DigitalOcean
droplets in December 2026 (CLASP 5.0). Every figure here is either
**measured** (a run you can repeat with `tools/clasp-bench`) or an
**estimate** worked out from the measured ones; the tables say which.

## The two numbers that size a relay

**Memory sets how many clients.** An idle WebSocket client costs the relay
about 12.9 KB and the kernel about 3.8 KB, so about 17 KB in all. With
traffic, socket buffers bring it to 20 to 27 KB. Native TLS (`--ws-tls`)
adds about 8 KB per client. Ubuntu and the relay's own base take about
250 MB.

**CPU sets how many messages.** Count deliveries: one message sent to 50
subscribers is 50 deliveries. One shared vCPU makes about 50,000
deliveries a second with a p99 under 40 ms, and about 100,000 a second at
saturation (everything still delivered, the tail longer). Taking messages
in costs more than sending them out: one vCPU routes about 20,000 to
25,000 separately published messages a second. Measured on the $24
droplet, 25,000 a second from 1,000 publishers to one subscriber took 1.10
cores, about 23,000 a second per vCPU.

So the question is how many clients, and how many messages each of them
receives a second. 25,000 clients that each receive 2 messages a second
need 50,000 deliveries a second: the $6 droplet's comfortable limit.

**`--max-sessions` caps the clients at 1000 by default.** Past it the relay
refuses new connections, whatever the server could hold. Every client
count in the table below needs it raised (0 is no limit), along with the
file-descriptor limit and, with Docker or a firewall, the connection
tracking table ([Scaling and Tuning](scaling.md)):

```bash
clasp-relay --max-sessions 25000
```

## Per droplet size

Plain WebSocket, one relay started with `--max-sessions` raised, nothing
else on the droplet. The connection figures assume light traffic. Behind
Caddy on the same droplet, count 110 to 230 KB more per client for Caddy.

| Droplet | Clients | Deliveries/s, p99 under ~50 ms | Deliveries/s at saturation | Basis |
|---|---|---|---|---|
| $4: 1 vCPU, 512 MB | about 10,000 | about 40,000 | about 80,000 | estimate |
| $6: 1 vCPU, 1 GB | **25,000** (out of memory near 38,000) | **49,000** (rooms, p99 38 ms) | **100,000** (fan-out, all delivered) | measured |
| $8: 1 vCPU, 1 GB, premium Intel | 25,000 (memory is the limit) | about 60,000 | about 120,000 | estimate |
| $12: 1 vCPU, 2 GB | about 70,000 | about 50,000 | about 100,000 | estimate |
| $18: 2 vCPU, 2 GB | about 70,000 | about 100,000 | about 245,000 | estimate from the $24 |
| $24: 2 vCPU, 4 GB | about 180,000 (20,000 measured at 290 MB) | **100,000** (fan-out, p99 31 ms) | **245,000** (rooms, all delivered, p99 0.56 s) | measured |
| $48: 4 vCPU, 8 GB | about 350,000 | about 200,000 | about 450,000 | estimate |
| $96: 8 vCPU, 16 GB | about 700,000 | about 400,000 | about 900,000 | estimate |

Measured over time: a $6 relay held 20,501 clients for 72 hours with
19,600 room deliveries and 5,000 parameter updates a second, at 60 to 65%
of its vCPU. All 5.08 billion room deliveries arrived (p99 70 ms), no
client was dropped, and memory grew from 287 to 333 MB over the first 60
hours and then stayed there (`tools/clasp-bench/results/2026-12-16-c`).

Notes:

- A higher price at the same memory buys CPU, not clients: the $8 droplet
  holds the same 25,000 as the $6.
- Shared vCPUs share their host. The hypervisor took 2 to 40% of the CPU
  (steal) in some runs; tail latency suffers first. CPU-Optimized droplets
  have dedicated vCPUs.
- Estimates past 8 vCPUs are not measured. At 32 vCPUs and 64 GB, memory
  alone would allow 2.5 to 3 million idle clients, but contention in the
  router's shared maps, the subscription index at that size, kernel
  limits and reconnect storms have not been tested past 25,000 clients on
  one relay. For more than one server's worth, run a [cluster](cluster.md).

## Against other servers

On one 2 vCPU, 4 GB droplet, one server at a time, the same load from the
same tool (stage V2 in `tools/clasp-bench/results/2026-12-18-v2`):

| Scenario | CLASP (WebSocket) | CLASP (MQTT port) | Centrifugo | Mosquitto | NanoMQ | EMQX |
|---|---|---|---|---|---|---|
| Fan-out, 100,000 deliveries/s | 100%, p99 31 ms | 100%, p99 76 ms | 100%, p99 40 ms | 45% | 58% | 26% |
| Rooms, 245,000 deliveries/s | 100%, p99 0.56 s | 100%, p99 2.5 s | 98.9%, p99 5.1 s | 26% | 9% | 4% (killed, out of memory) |
| Fan-in, 25,000 messages/s to one client | 99.95%, p99 16 ms | 99.8%, p99 7 ms | 100%, p99 51 ms | 100%, p99 13 ms | 59% | 0% (client closed by its overload policy) |
| Memory per idle client | 13.6 KB | 17.3 KB | 35.7 KB | 1.0 KB | 13.0 KB | 36.9 KB |

Each server ran with its own defaults; EMQX and Centrifugo in particular
have tuning that would change their rows. Mosquitto is single-threaded and
by far the smallest: if memory per idle client is what matters, it wins.

## When one subscriber takes a lot

Each WebSocket client has a send queue of 256 droppable messages or 1 MiB,
whichever fills first (`--max-queued-messages`, `--max-queued-bytes`).
Small messages fill the count long before the bytes. When a client reads
slower than it is sent, past that point parameters coalesce to their latest value, streams and
gestures drop their oldest, and events are refused and counted (the
client gets ERROR 503, and one that keeps falling behind is disconnected).
A collector subscribed to many publishers takes bursts that can fill the
default: in the fan-in test above, 0.05% of events were refused. Raise
both bounds for such clients:

```bash
clasp-relay --max-queued-messages 16384 --max-queued-bytes 16777216
```

Memory per client can grow to the bound only while that client is behind;
idle and keeping-up clients do not use it.

## Next Steps

- [Scaling and Tuning](scaling.md): file descriptors, sysctls and backpressure
- [Running a Cluster](cluster.md): more than one relay
- [Metrics](../reference/metrics.md): watch connections, deliveries and drops
