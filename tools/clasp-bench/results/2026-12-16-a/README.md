# Stage A: one relay on the marketplace droplet (G1 baseline, M3/M4)

2026-12-16, DigitalOcean sfo3. Target `s-1vcpu-1gb` (the marketplace
image's size, shared vCPU), load `c-4-intel`, over the VPC. Relay and bench
from commit 1beb99c, `--features full`, `RUST_LOG=info` unless the run name
starts with `warn-`. Scenarios are in `tools/clasp-bench/scenarios/`; the
rig is `tools/clasp-bench/rig/` (`stage-a.sh` lists every run and its
flags). `SUMMARY-table.md` is `summarize.py` over this directory.

Modes: `native` is the binary under systemd; `docker` the binary in a
container with published ports (the marketplace layout without TLS);
`caddy` is the marketplace layout: Caddy 2.11 in Docker terminating TLS
(`wss://`) in front of the relay container.

## Read this first: steal

The target is a shared vCPU, and steal (time the hypervisor gave to other
tenants) ran from 0.1% to 55% between runs, sometimes inside one. Latency
and throughput figures from runs with steal above about 10% say more about
the neighbours than about the relay. Counts (connections held, alive,
delivered at 100%) and memory are reliable; latency percentiles only where
steal is low. Repeat runs on a dedicated CPU before quoting latency.

## What it holds (native)

| | result |
|---|---|
| Idle WebSocket connections, 1 GB | 25,000 held and alive. Relay 12.9 KB each, kernel TCP 3.8 KB. 50,000 does not fit: 38,740 connected, 23,540 alive, 46 MB free. G3 (50k on 1 GB) needs about 8 KB per connection in all. |
| Rooms (5,000 clients in rooms of 50, 1,000 events/s in) | 49,000 deliveries/s, 100% delivered, p50 5.4 ms, p99 38 ms, relay CPU 58% (steal 4.9%). With auth (`rooms-auth`) the same, p99 97 ms. |
| Fan-out (50 to 100 events/s to 1,000 subscribers) | 25k, 50k and 100k deliveries/s all at 100%. p99 178 to 349 ms with steal 2 to 37%; CPU 78% at 100k/s. |
| Slow consumers in a fan-out | 100% delivered to the others, p99 148 ms. |
| Reconnect storm (10,000 clients dropped at once) | All back in 9.1 s. |
| Param fan-in (1,000 publishers, one subscriber of all) | Params coalesce to the latest value per address, so the subscriber gets fewer values than were sent, by design. At 12.5k sets/s 52% were delivered (steal 42%); in Docker with no steal at 25k/s, 28%, p99 40 ms, relay CPU 70%. The profile (`perf-fanin-25k/perf.txt`) is spread out: kernel socket work, allocation, WebSocket framing, subscriber lookup, rule hashing; no single hot spot. |

G2's "p99 under 10 ms at half load" is not met on this size; rooms at
5,000 clients comes closest (p99 38 ms).

## Findings that changed the product

- **Conntrack (fixed, db7341d).** Installing Docker loads connection
  tracking, and a 1 GB droplet's table holds 8,192 entries. Every Docker
  and Caddy run that went past that stopped there: `docker-idle-subscribed`
  8,179 of 10,000, `caddy-idle-25k` 1,936 of 25,000 (two entries per
  client). The marketplace image now raises the table to 131,072.
- **Connection logs (changed, 179f755).** At `info` the relay logged four
  lines per connection. During a 10,000 client connect journald took 17%
  and rsyslog 11% of the CPU against the relay's 28%. With `RUST_LOG=warn`
  (`warn-idle-subscribed`) all 10,000 connected and stayed alive, against
  7,690 at `info`; steal differed too (4.8% against 29.9%), so the size of
  the effect is not measured cleanly. The lines are now `debug` and logs go
  through a non-blocking queue.
- **Full snapshot on connect (documented, 8a2a3ee).** Found setting up the
  soak: 20,000 clients connecting to a relay holding 500 params were each
  queued a full snapshot, and the 1 GB relay was OOM killed.
  `--welcome-snapshot empty` avoids it.

## Caddy (marketplace TLS)

Caddy costs 110 to 230 KB per WSS connection (the relay 13 to 25 KB) and
adds latency: fan-out p50 126 ms against 32 ms native, rooms p99 612 ms
against 38 ms, reconnect storm 35 s against 9 s. On a 1 GB droplet Caddy,
not the relay, limits connections to a few thousand. G2's 25,000 WSS needs
TLS in the relay (E10) or a bigger droplet.

With the conntrack table raised (`ct-` runs) Docker and Caddy still fell
short of 10,000 (3,568 and 542, connect timeouts), but those runs had 18 to
25% steal and are not conclusive. Repeat on a dedicated CPU.

## Known gaps in this data

- The rig's `relay-warnings.txt` files were all empty: it asked journald
  for warning priority, and the relay's lines on stdout are all filed at
  info. They were removed; the rig now matches the level in the line.

- `fanin-25k`: its monitor file held samples from earlier tries, so its
  memory figures are wrong; the delivery figures are right.
- Monitors left running by a `pkill` that matched itself appended to some
  `target.jsonl` files; `summarize.py --trim` has removed samples outside
  each run.
