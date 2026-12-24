# Benchmark rig on DigitalOcean

Scripts that create droplets, run clasp-bench against a relay on them, and
destroy them. They run from a workstation with `doctl` logged in
(`doctl auth init`) and an SSH key the account knows (`RIG_SSH_KEY`, default
`~/.ssh/id_ed25519`).

## Cost control

Every droplet is named `cb-*`, tagged `clasp-bench`, and given a lifetime
when it is created. `rig.sh up` starts a guard process on the workstation
(kept awake with `caffeinate`) that copies a droplet's `/root/results` and
destroys it once its lifetime is over, whether or not anyone is watching.
Nothing here touches a droplet without the tag and the name.

```sh
tools/clasp-bench/rig/rig.sh status   # what runs, for how long, what it cost
tools/clasp-bench/rig/rig.sh down     # copy results, destroy every cb-* droplet
```

DigitalOcean bills a droplet per second (at least 60 s or $0.01) from
creation until it is destroyed; a powered-off droplet still bills. Every
create and destroy is logged in `ledger.tsv` in the rig's state directory
(`STATE` at the top of `rig.sh`).

## Stages

| script | droplets | what |
|---|---|---|
| `stage-a.sh` | `cb-target` (s-1vcpu-1gb), `cb-load` (c-4-intel) | single relay baseline: the scenarios in `scenarios/` on a $6 droplet; plain WS, the same binary in Docker, and the marketplace layout (Caddy in front, WSS); larger connection counts and rates; auth mode; perf profiles |
| `stage-c.sh` | `cb-soak` (s-1vcpu-1gb), `cb-soak-load` | the 72 h soak |
| `stage-d.sh` | `cb-nats-1..3` (s-2vcpu-4gb), `cb-pod-1..N` (s-1vcpu-1gb), `cb-load` | the cluster tests: scaling over pods, and pod kill, rolling upgrade, NATS server kill, a pod cut off from NATS for 5 and 60 s, NATS split, Redis down, slow pod, clock skew, reconnect storm |
| `stage-v2.sh` | `cb-target` (s-2vcpu-4gb), `cb-load` (c-4-intel) | CLASP against Mosquitto, EMQX, NanoMQ and Centrifugo under the same load, with `clasp-compare`; `summarize-v2.py` makes its table |

Each of stages A, C and D takes `setup`, then `runs` (or `peek` for the soak) and `fetch`; `stage-v2.sh` takes `setup`, `runs` and `down`.
`stage-a.sh` builds the relay (`--features full`, as the Docker image) and
clasp-bench on `cb-load` from `git archive HEAD`, so results name the
commit they measured (`COMMIT` in the build). The other stages copy those
binaries.

`stage-d.sh` also takes `build` (rebuild both on `cb-load` at HEAD) and
`deploy` (that relay onto every pod, restarting each), and `runs` takes
one run name or several (`ONLY="scale-2 cut-60s"` works too).

`local-cluster.sh` runs two relays on a local NATS (three servers with
`CLUSTER=1`) with the rooms scenario across both: the cheap way to try a
cluster question before paying for droplets.

Publishers and subscribers of a run share one clasp-bench process, so
latency is measured on one clock; no clock sync between machines is needed.

## Results

`tools/clasp-bench/results/<date>-<stage>/<run>/` holds `result.json` and
`intervals.jsonl` from clasp-bench, `target.jsonl` from the target's monitor
(relay, Caddy and Docker memory and CPU, CPU steal, kernel TCP memory,
conntrack), and `perf.txt` for profiled runs. `summarize.py` turns a stage
directory into a table:

```sh
python3 tools/clasp-bench/rig/summarize.py tools/clasp-bench/results/2026-12-16-a
```

## On the droplets

`remote/` holds what runs there: `build.sh` (toolchain and build),
`target.sh` (the relay natively, in Docker, or behind Caddy as in the
marketplace image, with that image's sysctls), `monitor.sh`, `sysinfo.sh`,
`nats.sh` (one server of a three-server JetStream cluster),
`pod.sh` (a cluster relay and its faults), `lb.sh` (HAProxy and Redis) and
`servers.sh` (the servers stage V2 compares).
