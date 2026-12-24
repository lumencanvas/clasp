# Stage C: the 72 h soak

2026-12-16 to 2026-12-19 UTC, DigitalOcean sfo3. One relay on `cb-soak`
(`s-1vcpu-1gb`, the $6 droplet: 1 shared vCPU, 961 MB), started natively
with the defaults of `rig/remote/target.sh` (no auth, no persistence). Two
clasp-bench processes ran on `cb-soak-load` (`s-2vcpu-4gb`) for 259,200 s
each, over the private network. Relay and bench at 5.0.0 as built on
2026-12-16. The guard destroyed both droplets on 2026-12-20 after fetching
the results.

| run | clients | load | delivered | latency p50 / p99 / p999 | dropped |
|---|---|---|---|---|---|
| rooms-of-50 | 20,000 in rooms of 50 | 400 events/s in, 19,600/s out | 100% (5,080,320,000) | 2.5 / 70 / 250 ms | 0 |
| fanin-25k | 500 senders, 1 reader | 5,000 param SETs/s in | 99.78% | 1.7 / 35 / 92 ms | 0 |

Every connection opened on the first try and stayed open for the whole run
(`open` never fell below 20,000 and 501 in any interval). No gaps, reorders
or repeats in rooms. The fan-in shortfall is coalescing: a param keeps its
newest value, so a SET overtaken by the next SET to the same address before
it reaches the reader is not sent (2,916,718 of 1,296,000,000, none out of
order).

## The relay over 72 hours

From `target-every-120s.jsonl` (sampled every 10 s on the droplet, one
sample in twelve kept here):

| hours | relay RSS | relay CPU | MemAvailable |
|---|---|---|---|
| 0.5 | 287 MB | 63% | 360 MB |
| 6 | 307 MB | 62% | 328 MB |
| 24 | 325 MB | 61% | 304 MB |
| 48 | 331 MB | 60% | 300 MB |
| 60 | 333 MB | 61% | 297 MB |
| 72 | 333 MB | 61% | 297 MB |

Memory grew by 46 MB in the first 60 hours, most of it in the first day,
and then not at all for the last 12. CPU held between 60 and 65% of the
vCPU. The hypervisor took 1.2% of the CPU on average (steal), 17.6% at
worst. When the clients left at 72 h, MemAvailable rose to 440 MB and stayed
there; the relay's RSS first fell to 62 MB and then climbed to 257 MB with
no clients and no CPU use, which is the allocator's accounting, not
allocation (MemAvailable did not move).

## Tail latency

The median minute had a p99 of 45 ms (rooms) and 25 ms (fan-in). 640 of
4,321 rooms minutes and 49 fan-in minutes had a p99 above 100 ms, and the
slowest single delivery in each run took about 3 s. Those minutes are not
random: 558 of the 640 fall on a 300 s beat from the start of the runs, and
the fan-in run, started 60 s later, has its slow minutes on the same wall
clock seconds. The relay's CPU, steal and memory show nothing at those
moments.

A local rerun found no such beat in the relay. A release relay on a Mac
with 5,000 room clients, the bench started 150 s after the relay so that
the relay's 300 s marks and the bench's fall at different times, held a p99
of 3 ms with no slow interval for 6.5 minutes across both marks. The beat
most likely came from the droplets themselves (both bench processes shared
`cb-soak-load`, which ran no monitor), so it is reported here and not
counted against the relay. `stage-c.sh` now runs the monitor on the load
droplet as well, so a later soak can tell which side a stall came from.

## Files

- `rooms-result.json`, `fanin-result.json`: the bench's final results.
- `rooms-intervals.jsonl`, `fanin-intervals.jsonl`: one line a minute.
- `rooms-stderr.txt`, `fanin-stderr.txt`: the one-line summaries.
- `target-every-120s.jsonl`: relay and droplet samples (`rig/remote/monitor.sh`).
- `target-sysinfo.json`, `load-sysinfo.json`: kernel, sysctls and limits.
