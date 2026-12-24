# Stage D, fourth batch: after the scan and outage fixes

2026-12-18 UTC, DigitalOcean sfo3, the same cluster as `2026-12-16-d`
(three NATS 2.11 servers on `s-2vcpu-4gb`, five relay pods on
`s-1vcpu-1gb` with `--state-backend kv --kv-replicas 3`, HAProxy and the
bench on `c-4-intel`). Relay and bench at 260e776, which adds three changes
since `2026-12-17-d2`:

- a8983b5: a param scan whose first pull finds no responder retries instead
  of failing;
- 7ee4257: scan failures log one line per 10 s window, not one per subject;
- ebb52dd: after a NATS outage a pod sends the latest SET per address and
  events younger than 5 s, and drops the rest of what it held.

Runs: scale-1, scale-2, scale-5, nats-kill and cut-60s, on a fresh cluster.
Cost: about $0.16 (eight droplets for 0.2 h, `cb-load` for about 0.8 h
including the build; its create row is missing from the ledger because
doctl answered 401 to the create that went through).

| run | delivered | latency p99 | cross-pod p99 | converged |
|---|---|---|---|---|
| scale-1 | 100% | 3.2 ms | | |
| scale-2 | 100% | 5.1 ms | 5.6 ms | |
| scale-5 | 100% | 25 ms | 27 ms | |
| nats-kill | 99.0% | 27 ms | 49 ms | 3 to 24 ms on every pod |
| cut-60s | 84.7% | 2.2 s | 2.9 s | 24 ms |

No gaps, reorders or repeats in the scaling runs. `from_earlier_runs`
(20,335 at scale-2, 77,616 at scale-5) counts the previous run's last
values that a pod read from the buckets and sent on subscribe; see
`2026-12-16-d/README.md`.

## The 60 s cut, before and after

| | `2026-12-17-d2` (f8e76d8) | this batch (260e776) |
|---|---|---|
| latency p99 | 39 s | 2.2 s |
| latency p999 | 58 s | 58 s |
| delivered | 86.1% | 84.7% |
| converged after the heal | 15 ms | 24 ms |

Before, the cut pod sent everything its NATS client had buffered when the
cut healed, a minute of SETs, each up to 60 s late. Now it sends each
address's latest SET once and drops the values before it. The p999 is
those latest values: written during the cut, so up to 60 s old when they
arrive, as intended. The ratio fell because the dropped values are no
longer delivered a minute late, not because anything current was lost.

## Warnings

- Scan failures: three lines on all five pods for the whole batch, two of
  them window summaries.
- Write-back: 173 lines, all from 01:16:13 to 01:16:18, the 5 s after the
  NATS server kill, on the three pods connected to that server. The values
  were queued again and written once the pods reconnected (convergence 3 to
  24 ms). One line per failed flush is still about 15 a second per pod, so
  write-back failures now get the same 10 s window as scans (see the commit
  after this one).
