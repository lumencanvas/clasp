# Stage V2: CLASP against MQTT brokers and Centrifugo

2026-12-18. One server at a time on the same droplet, the same load from
the same tool (`clasp-compare`, commit 8499533), the same 64-byte bodies.
Delivery and latency are measured on the load side: a message counts when
a subscriber that should get it does, inside the window; latency is from
the publisher's send to the subscriber's receipt (same clock, one machine).

- **Target:** cb-target, s-2vcpu-4gb (2 shared vCPU, 4 GB, $24/month),
  Ubuntu 24.04, sfo3. Each server with its defaults except: no connection
  cap, a 1M file limit, anonymous access. Docker servers on host
  networking.
- **Load:** cb-load, c-4-intel (4 dedicated vCPU), over the VPC.
- **Servers:** `versions.txt`. CLASP is the 5.0 relay twice: its WebSocket
  port with the CLASP protocol (`clasp-ws`) and its MQTT port
  (`clasp-mqtt`, MQTT 3.1.1 into the same router).
- **Protocols:** MQTT 3.1.1 QoS 0 for Mosquitto, EMQX, NanoMQ and
  clasp-mqtt; CLASP events for clasp-ws; Centrifugo's JSON protocol over
  WebSocket (client-side publish, insecure mode). No TLS anywhere.
- **Scenarios:** connect at 1000/s, subscribe, 2 s to settle, 5 s warmup,
  30 s measured (idle 20 s), 3 s drain.
  - `idle-20k`: 20,000 connections, no traffic.
  - `fanout-50k` / `fanout-100k`: 1 publisher at 50 / 100 per second, 1,000
    subscribers (50,000 / 100,000 deliveries a second).
  - `rooms-1k` / `rooms-5k`: 5,000 clients in rooms of 50, each publishing
    0.2 / 1 per second to its room (49,000 / 245,000 deliveries a second).
  - `fanin-25k`: 1,000 publishers at 25 per second, 1 collector (25,000 a
    second into one connection). MQTT and CLASP use one wildcard
    subscription; Centrifugo has no wildcards, so the collector subscribes
    to 1,000 channels (`client.channel_limit` raised to 2048 from 128).
- **Columns:** server CPU in cores (of 2) and host busy (both vCPUs, 100%
  is saturated) over the window, from `/proc` on the target
  (`*.samples.jsonl`); server RSS in the middle of the window. Steal is
  the hypervisor's share; under 10% everywhere, so no run was repeated.

Cost: about $0.42 (2.1 h of both droplets, a first pass included).

## Results

### idle-20k

| server | connected | open at end | server RSS | per connection | server CPU | steal |
|---|---|---|---|---|---|---|
| clasp-mqtt | 20,000 | 20,000 | 363 MB | 17.3 KB | 0.01 | 1.4% |
| mosquitto | 20,000 | 20,000 | 28 MB | 1.0 KB | 0.00 | 0.0% |
| emqx | 20,000 | 20,000 | 964 MB | 36.9 KB | 0.08 | 1.0% |
| nanomq | 19,316 | 19,316 | 246 MB | 13.0 KB | 1.40 | 0.3% |
| clasp-ws | 20,000 | 20,000 | 290 MB | 13.6 KB | 0.01 | 0.9% |
| centrifugo | 20,000 | 20,000 | 758 MB | 35.7 KB | 0.24 | 1.7% |

### fanout-50k

| server | connected | delivered | per second | p50 ms | p99 ms | max ms | server CPU | host busy | server RSS | steal |
|---|---|---|---|---|---|---|---|---|---|---|
| clasp-mqtt | 1,001 | 100.00% | 50,000 | 7.5 | 60.4 | 287 | 1.01 | 57% | 53 MB | 6.6% |
| mosquitto | 1,001 | 100.00% | 50,000 | 206.2 | 622.1 | 667 | 0.92 | 64% | 9 MB | 8.1% |
| emqx | 1,001 | 69.40% | 34,699 | 6967.3 | 12124.2 | 12214 | 1.86 | 97% | 293 MB | 2.4% |
| nanomq | 1,001 | 100.00% | 50,000 | 29.0 | 584.2 | 670 | 1.66 | 88% | 16 MB | 0.4% |
| clasp-ws | 1,001 | 100.00% | 50,000 | 8.7 | 31.5 | 66 | 1.05 | 61% | 50 MB | 7.6% |
| centrifugo | 1,001 | 100.00% | 50,000 | 11.5 | 2416.6 | 2591 | 1.49 | 79% | 126 MB | 1.1% |

### fanout-100k

| server | connected | delivered | per second | p50 ms | p99 ms | max ms | server CPU | host busy | server RSS | steal |
|---|---|---|---|---|---|---|---|---|---|---|
| clasp-mqtt | 1,001 | 100.00% | 100,000 | 11.4 | 76.3 | 460 | 1.59 | 90% | 53 MB | 3.1% |
| mosquitto | 1,001 | 44.91% | 44,911 | 11608.1 | 19398.7 | 19546 | 0.97 | 62% | 9 MB | 4.1% |
| emqx | 1,001 | 26.37% | 26,371 | 17383.4 | 24985.6 | 25117 | 1.89 | 98% | 292 MB | 2.5% |
| nanomq | 1,001 | 58.15% | 58,155 | 9101.3 | 15433.7 | 15606 | 1.69 | 89% | 21 MB | 0.3% |
| clasp-ws | 1,001 | 100.00% | 100,000 | 8.2 | 31.2 | 91 | 1.79 | 94% | 49 MB | 3.8% |
| centrifugo | 1,001 | 100.00% | 100,000 | 15.5 | 39.8 | 71 | 1.76 | 91% | 131 MB | 0.5% |

### rooms-1k

| server | connected | delivered | per second | p50 ms | p99 ms | max ms | server CPU | host busy | server RSS | steal |
|---|---|---|---|---|---|---|---|---|---|---|
| clasp-mqtt | 5,000 | 100.00% | 49,000 | 1.2 | 62.5 | 297 | 0.95 | 58% | 114 MB | 2.3% |
| mosquitto | 5,000 | 100.00% | 49,000 | 2.4 | 111.9 | 158 | 0.83 | 54% | 12 MB | 2.9% |
| emqx | 5,000 | 98.09% | 48,063 | 2601.0 | 6320.1 | 8970 | 1.89 | 98% | 951 MB | 4.2% |
| nanomq | 5,000 | 100.00% | 48,998 | 64.4 | 1828.9 | 1887 | 1.67 | 90% | 63 MB | 2.4% |
| clasp-ws | 5,000 | 100.00% | 49,000 | 1.5 | 14.2 | 39 | 1.03 | 62% | 98 MB | 9.1% |
| centrifugo | 5,000 | 100.00% | 48,998 | 1.8 | 161.0 | 993 | 1.31 | 73% | 284 MB | 1.1% |

### rooms-5k

| server | connected | delivered | per second | p50 ms | p99 ms | max ms | server CPU | host busy | server RSS | steal |
|---|---|---|---|---|---|---|---|---|---|---|
| clasp-mqtt | 5,000 | 100.00% | 244,994 | 1166.3 | 2531.3 | 3879 | 1.78 | 94% | 138 MB | 1.8% |
| mosquitto | 5,000 | 26.36% | 64,584 | 17170.4 | 24936.4 | 25592 | 0.96 | 70% | 12 MB | 2.8% |
| emqx | 5,000 | 3.54% | 8,666 | 23281.7 | 27148.3 | 30573 | -0.45 | 100% | 2801 MB | 4.7% |
| nanomq | 5,000 | 9.49% | 23,243 | 25378.8 | 30146.6 | 31195 | 1.71 | 93% | 65 MB | 8.0% |
| clasp-ws | 5,000 | 100.00% | 244,992 | 111.8 | 564.2 | 996 | 1.72 | 90% | 137 MB | 1.0% |
| centrifugo | 5,000 | 98.89% | 242,228 | 1076.2 | 5148.7 | 12321 | 1.90 | 98% | 388 MB | 0.4% |

### fanin-25k

| server | connected | delivered | per second | p50 ms | p99 ms | max ms | server CPU | host busy | server RSS | steal |
|---|---|---|---|---|---|---|---|---|---|---|
| clasp-mqtt | 1,001 | 99.82% | 24,956 | 0.9 | 6.6 | 40 | 0.96 | 53% | 43 MB | 2.0% |
| mosquitto | 1,001 | 100.00% | 25,000 | 1.3 | 13.4 | 28 | 0.70 | 47% | 9 MB | 6.6% |
| emqx | 1,001 | 0.00% | 0 | 0.0 | 0.0 | 0 | 1.56 | 81% | 285 MB | 0.8% |
| nanomq | 1,001 | 59.43% | 14,858 | 4329.5 | 7598.1 | 7680 | 1.49 | 84% | 15 MB | 4.0% |
| clasp-ws | 1,001 | 99.95% | 24,988 | 1.2 | 15.8 | 56 | 1.10 | 63% | 42 MB | 4.8% |
| centrifugo | 1,001 | 100.00% | 25,000 | 2.5 | 51.4 | 114 | 1.53 | 81% | 144 MB | 0.7% |

## What it says

**Delivery under load.** CLASP is the only server that delivered everything
in every traffic scenario, on both its ports (fan-in 99.8 to 99.95%, see
below). At the heaviest load (rooms-5k, 245,000 deliveries a second on 2
vCPU) clasp-ws delivered 100% at p99 0.56 s and Centrifugo 98.9% at p99
5.1 s; Mosquitto, NanoMQ and EMQX fell to 26%, 9% and 4% with p50 over 17
s. Fan-out at 100,000 a second: CLASP (both ports) and Centrifugo 100%;
Mosquitto 45%, NanoMQ 58%, EMQX 26%.

**Latency.** clasp-ws has the lowest p99 in every traffic scenario but
fan-in, where clasp-mqtt is lowest (6.6 ms) and clasp-ws (15.8) is close to
Mosquitto (13.4). At light load the MQTT brokers are close in the median
(rooms-1k p50: clasp-mqtt 1.2 ms, clasp-ws 1.5, Mosquitto 2.4, Centrifugo
1.8) but not in the tail (p99 14 ms clasp-ws, 112 Mosquitto, 161
Centrifugo, 1.8 s NanoMQ, 6.3 s EMQX).

**Server memory under traffic.** Mosquitto is far smaller (9 to 12 MB
against CLASP's 40 to 140 MB) and NanoMQ too (15 to 65 MB). EMQX and
Centrifugo are larger than CLASP (285 MB to 2.8 GB and 126 to 388 MB).

**EMQX on 2 vCPU / 4 GB with defaults** saturated the CPU in every traffic
scenario (97 to 100% busy) and was killed by the kernel for memory in
rooms-5k in both passes (3.6 GB, `target-oom.txt`). In fan-in it closed
the collector on purpose: its default `force_shutdown` policy ends a
connection whose mailbox passes 1,000 messages (log line
`mailbox_overflow`), so the collector got nothing. These are EMQX's
protections working as configured, on a droplet smaller than it is sized
for; a tuned EMQX would do better.

## Where CLASP loses

- **Idle memory.** Per idle connection: Mosquitto 1.0 KB, clasp-ws 13.6
  KB, NanoMQ 13.0 KB, clasp-mqtt 17.3 KB, Centrifugo 35.7 KB, EMQX 36.9 KB.
  Mosquitto holds 20,000 idle clients in 28 MB where CLASP takes 290 MB.
  CLASP's per-connection cost is its router session (state, subscriptions,
  rate limiter, queue) plus a tokio task and the WebSocket buffers;
  MQTT through CLASP costs another 4 KB for the adapter's own session.
- **Memory with traffic** is 5 to 10 times Mosquitto's in every scenario.
- **Fan-in loses a little.** 0.05% (clasp-ws) and 0.18% (clasp-mqtt) of
  fan-in messages were dropped where Mosquitto and Centrifugo delivered
  100%. The router logged the collector as "not keeping up"
  (`clasp-drop-warnings.txt`): each session's send queue is bounded at
  1 MB, and when a burst fills it CLASP drops best-effort messages and
  tells the client (ERROR 503) rather than grow. The bound is fixed in the
  transport; the relay has no flag for it. That is the design (bounded
  memory per client), but a relay meant for a few heavy collectors should
  be able to raise it.
- **The MQTT port is slower than the WebSocket port** in fan-out and rooms
  (rooms-5k p50 1.2 s against 0.11 s), though it still delivered 100%. The
  router encodes each message once for every subscriber, but the MQTT
  adapter then decodes that frame and builds an MQTT packet again for each
  subscriber (`adapters/mqtt_server/sender.rs`), so its fan-out work grows
  with the subscriber count where the WebSocket path only copies bytes.
- **CPU per delivery** is about the same as the others, not lower: at
  fanout-50k clasp-ws used 1.05 cores, Mosquitto 0.92 (its one thread),
  Centrifugo 1.49, NanoMQ 1.66. CLASP wins by not falling behind, not by
  using less CPU.
- Mosquitto is single-threaded: its CPU tops out at one core (0.96), which
  is why it falls behind past about 50,000 deliveries a second. On one
  vCPU (the $6 droplet) the gap to CLASP would be smaller.

## Caveats

- One run per cell (a first pass with broken CPU sampling showed the same
  delivery and latency picture). A shared-CPU droplet: steal was 0 to 9%.
- Defaults are each project's own; EMQX in particular has tuning (mailbox
  and heap limits, schedulers) that would change its rows.
- QoS 0 for MQTT. CLASP events are best effort too. No persistence, no
  auth, no TLS.
- NanoMQ accepted 19,316 of 20,000 idle connections at 1,000/s (the rest
  timed out at 10 s); its idle CPU stayed at 1.4 cores after connecting.
- The load generator is CLASP's own; its MQTT and Centrifugo clients are
  small hand-written ones in `src/compare/` (QoS 0, keepalive off).

## Reproduce

```
cd tools/clasp-bench/rig
STAGE=2026-12-18-v2 ./stage-v2.sh setup     # creates cb-target and cb-load
STAGE=2026-12-18-v2 ./stage-v2.sh runs      # about 70 minutes
./stage-v2.sh down
python3 summarize-v2.py ../results/2026-12-18-v2
```
