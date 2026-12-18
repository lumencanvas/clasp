# Stage D: the cluster tests (C6)

2026-12-17 UTC, DigitalOcean sfo3. Three NATS 2.11 servers in one
JetStream cluster (`s-2vcpu-4gb`), five relay pods (`s-1vcpu-1gb`, one
relay each, `--state-backend kv --kv-replicas 3`, Redis presence on the load
droplet), HAProxy and the bench on `cb-load` (`c-4-intel`). Every run is the
rooms scenario with params: rooms of 50, a SET every 5 s from each client,
2,000 clients per pod. `stage-d.sh` lists every run and its fault.

Four batches:

| directory | relay | bench | what |
|---|---|---|---|
| `2026-12-16-d` | 8a2a3ee | 8a2a3ee | every run; scaling twice (once on a fresh cluster) |
| `2026-12-17-d2` | f8e76d8 (fixes below) | f8e76d8 (repeats counted apart) | scale-2, scale-5, cut-60s, clock-skew again |
| `2026-12-17-d3` | f8e76d8, `--param-cache-keep 0` on two pods | f8e76d8 | scale-2, to rule the cache out |
| `2026-12-18-d4` | 260e776 (scan retry, outage sends) | 260e776 | scaling, nats-kill, cut-60s; see its README |

## Against the C6 criteria

| criterion | result |
|---|---|
| Cross-pod delivery p99 under 50 ms | 11 to 25 ms at 2 and 5 pods (same-pod p99 4.7 ms at 1 pod). Every in-window message delivered. |
| 99% of a killed pod's clients back within 30 s | All 2,000 back, rejoin p99 2.4 s (through HAProxy). |
| Rolling upgrade | All clients back each time, rejoin p99 3.1 s; latency p99 3.3 s while pods restart. |
| A value written elsewhere during a fault converges within 5 s of the heal | 4 to 26 ms after a NATS server kill, a 5 s cut and clock skew; NATS split 5 to 9 ms on four pods and 1.1 s on the fifth; the 60 s cut failed (no value after 30 s) and after the fix took 15 ms. |

Other faults, first batch:

- NATS server killed: 99.9% delivered, cross-pod p99 249 ms while clients
  of that server reconnect.
- One NATS server split from the other two for 30 s: 88.8% delivered (the
  minority's cross-pod traffic is lost while split), converged after.
- A pod cut off from NATS for 5 s: 99.9%, p99 2.5 s; for 60 s: see below.
- Redis down: 100%, no effect. One pod held to 50% CPU: 100%, p99 93 ms.
- Reconnect storm of 10,000 through HAProxy: all back, p50 0.9 s, max 1.8 s.

## Found and fixed

- **Clock stepping back (a697ac4, a bug since 4.5, single relays too).** On
  a pod whose clock went back 30 s, every write to an existing param was
  refused for 30 s: last write wins compared wall clock times. First batch:
  490,000 skipped values and a fifth of all deliveries missing for 25 s.
  After: 100%, no gaps.
- **A silent NATS connection (f8e76d8).** A pod whose NATS traffic was
  dropped noticed after 110 s (the client's 60 s ping interval), 42 s after
  the 60 s cut had healed, and missed every cross-pod signal until then; the
  convergence probe gave up at 30 s. The bus now pings every 5 s: the cut
  pod reconnects within seconds of the heal and the probe matched in 15 ms.
  With the pod reconnecting during the cut, its publishes buffered in the
  client go out after the heal, so that run's latency p99 is 39 s and its
  delivery ratio rose from 76% to 86%.
- **Write-back warning flood (f8e76d8).** With NATS unreachable a pod
  logged one warning per param on every flush; now one per flush.

## Not a relay problem: values from earlier runs

The first batch shows ratios above 1 and millions of "reordered" messages
at 2 and 5 pods, with no gaps. The params outlive a run in the cluster's
buckets, and the bench reused its addresses. A pod that does not hold a
param reads it in from the buckets when a client subscribes and sends it as
a live SET: the earlier run's last value, with a higher sequence number than
the new run's, so every later message from that publisher counted as
reordered, or as repeated where the numbers met. scale-1 shows none on a
fresh cluster and 1.1 million once earlier runs had left values.

Confirmed locally (`rig/local-cluster.sh`, two runs on one NATS with the
params dropped from memory between them): the second run received 596
earlier-run values as live SETs, then everything in order. The bench now
puts a run id in every message (5c12ccc) and counts such values as
`from_earlier_runs`. So the `reordered` and `repeated` counts in these
three directories are not evidence of anything; the second and third
batches predate the run id too.

## Seen, still to settle

- **One namespace, one bucket.** Params are spread over 16 buckets by
  their first address segment, so all of `/bench` (10,005 params, 2,000
  writes a second) went to one JetStream stream, one Raft group. Its scans
  timed out or found no leader for minutes after setup and after faults,
  and one replica was 491,127 operations behind at the end
  (`jsz-at-end.json` in d2). Settled 2026-12-17: measured locally with
  `crates/clasp-bus/examples/kv_load.rs` (three NATS servers, three
  replicas, five pods with 32 writes in flight each, alternated three
  times), one bucket took 19,000 to 30,000 writes a second and 16 buckets
  14,000 to 22,000, also with one CPU per NATS server. A single stream is
  not the limit at this load; the small shared-CPU NATS servers are. Part
  of the scan failures was a race, fixed in a8983b5: a scan's first pull
  could find no responder in a cluster (1 scan in 200 at 2,000 writes a
  second locally, now none). The user kept sharding by namespace; the
  cluster guide states the per-bucket figure.
- **Warnings.** The rig's warning files were empty for every run:
  `journalctl -p warning` filters on syslog priority, and the relay's JSON
  lines on stdout are all filed at info. Fixed in the rig; the empty files
  were removed. The warnings above come from reading the pods' journals
  directly.
