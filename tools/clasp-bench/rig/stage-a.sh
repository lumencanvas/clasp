#!/usr/bin/env bash
# Stage A: the G1 baseline (M3, M4) on a $6 droplet. Runs from this
# machine and drives two droplets over SSH: cb-target (s-1vcpu-1gb, the
# relay) and cb-load (c-4-intel, clasp-bench; sfo3 has no regular c-4). Publishers and subscribers share
# one process on cb-load, so latency needs no clock sync.
#
#   stage-a.sh setup        create both, build on cb-load, install
#   stage-a.sh runs [NAME]  every run below (or one), fresh relay each
#   stage-a.sh fetch        copy results here
#
# Results: tools/clasp-bench/results/<date>-a/<run>/ with result.json and
# intervals.jsonl from the bench, target.jsonl from the target's monitor,
# and sysinfo for both machines.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
RIG=$HERE/rig.sh
STAGE=${STAGE:-$(date +%Y-%m-%d)-a}
LOCAL=$ROOT/tools/clasp-bench/results/$STAGE
HOURS=${HOURS:-4}

on_target() { "$RIG" ssh cb-target "$@"; }
on_load() { "$RIG" ssh cb-load "$@"; }

setup() {
  "$RIG" up cb-target s-1vcpu-1gb "$HOURS" >/dev/null &
  "$RIG" up cb-load "${LOAD_SIZE:-c-4-intel}" "$HOURS" >/dev/null &
  wait
  local src
  src=$(mktemp -d)
  git -C "$ROOT" archive --format=tar HEAD | gzip >"$src/src.tar.gz"
  git -C "$ROOT" rev-parse HEAD >"$src/COMMIT"
  (cd "$src" && gzip -dc src.tar.gz >src.tar && tar -rf src.tar COMMIT && gzip -f src.tar)
  "$RIG" put cb-load "$src/src.tar.gz" /root/src.tar.gz
  rm -rf "$src"
  for host in cb-target cb-load; do
    "$RIG" ssh "$host" 'mkdir -p /root/rig /root/results /root/cfg'
    for f in "$HERE"/remote/*.sh; do "$RIG" put "$host" "$f" "/root/rig/$(basename "$f")"; done
  done
  "$RIG" put cb-target "$ROOT/tools/clasp-bench/configs/bench-app.json" /root/cfg/bench-app.json
  on_target '/root/rig/target.sh setup' &
  on_load 'bash /root/rig/build.sh' 2>&1 | tail -3
  wait
  # The target gets the relay over the VPC.
  local tpriv
  tpriv=$("$RIG" ip cb-target private)
  on_load "echo '$tpriv bench.test' >>/etc/hosts"
  "$RIG" ssh cb-load "cat /root/bin/clasp-relay" | "$RIG" ssh cb-target 'mkdir -p /root/bin && cat >/root/bin/clasp-relay && chmod +x /root/bin/clasp-relay'
  on_target '/root/bin/clasp-relay --version'
  mkdir -p "$LOCAL"
  on_target '/root/rig/sysinfo.sh' >"$LOCAL/target-sysinfo.json" 2>/dev/null || true
  on_load '/root/rig/sysinfo.sh' >"$LOCAL/load-sysinfo.json" 2>/dev/null || true
}

# run NAME MODE "RELAY ARGS" SCENARIO [--set k=v ...]
run() {
  local name=$1 mode=$2 relay_args=$3 scenario=$4
  shift 4
  if [ -n "${ONLY:-}" ] && [ "$ONLY" != "$name" ]; then return 0; fi
  local tpriv url dir=/root/results/$STAGE/$name
  tpriv=$("$RIG" ip cb-target private)
  case "$mode" in
    caddy) url=wss://bench.test:443 ;;
    *) url=ws://$tpriv:7330 ;;
  esac
  echo "== $name ($mode)"
  # shellcheck disable=SC2086
  on_target "${RELAY_ENV:-} /root/rig/target.sh start $mode $relay_args" || { echo "   relay did not start"; return 0; }
  on_target "mkdir -p $dir; nohup /root/rig/monitor.sh $dir/target.jsonl 1 </dev/null >/dev/null 2>&1 & echo \$! >/root/monitor.pid"
  local token_set=()
  if [[ $relay_args == *--auth-port* ]]; then
    local token
    token=$(on_load "curl -s -X POST http://$tpriv:7350/auth/guest -H 'content-type: application/json' -d '{}'" |
      python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
    token_set=(--set "token=$token")
  fi
  on_load "mkdir -p $dir && ulimit -n 1048576 && /root/bin/clasp-bench run /root/clasp/tools/clasp-bench/scenarios/$scenario.json \
    --set url=$url --set tls_accept_invalid_certs=true --set report_every_secs=1 \
    --set intervals_path=$dir/intervals.jsonl $* ${token_set[*]:-} \
    --out $dir/result.json 2>$dir/stderr.txt; tail -1 $dir/stderr.txt" || echo "   bench failed"
  on_target "kill \$(cat /root/monitor.pid) 2>/dev/null; journalctl -u clasp-relay --since '-10min' --no-pager -o cat 2>/dev/null | grep -E 'WARN|ERROR' | tail -50 >$dir/relay-warnings.txt; true"
}

# perf_run NAME MODE "RELAY ARGS" SCENARIO [--set ...]: the run, profiled
# for 20 s once traffic is up.
perf_run() {
  local name=$1
  if [ -n "${ONLY:-}" ] && [ "$ONLY" != "$name" ]; then return 0; fi
  (sleep 25; on_target "/root/rig/target.sh perf 20 /root/results/$STAGE/$name/perf.txt") &
  run "$@"
  wait
}

runs() {
  ONLY=${1:-}
  local native=native
  # M2 set, plain WS, native relay.
  run idle-bare $native "" idle-bare
  run idle-subscribed $native "" idle-subscribed
  run fanin-25k $native "" fanin
  run fanin-12k $native "" fanin --set rate=12.5
  run fanout-50k $native "" fanout
  run fanout-25k $native "" fanout --set rate=25
  run rooms $native "" rooms
  run reconnect-storm $native "" reconnect-storm
  run slow-consumers $native "" slow-consumers
  # G2 and G3 sizes.
  run idle-25k $native "" idle-subscribed --set connections=25000 --set connect_rate=2000
  run idle-50k $native "" idle-subscribed --set connections=50000 --set connect_rate=2000
  run fanin-50k $native "" fanin --set rate=50
  run fanout-100k $native "" fanout --set rate=100
  # Auth mode with the app-config policy (write rules on every rooms SET).
  run rooms-auth $native "--auth-port 7350 --app-config /root/cfg/bench-app.json" rooms
  # Profiles.
  perf_run perf-fanin-25k $native "" fanin --set duration_secs=60
  perf_run perf-fanout-50k $native "" fanout --set duration_secs=60
  # Docker: the same binary in a container, plain WS.
  run docker-idle-subscribed docker "" idle-subscribed
  run docker-fanin-25k docker "" fanin
  run docker-fanout-50k docker "" fanout
  # The marketplace layout: Caddy in front, WSS.
  run caddy-idle-subscribed caddy "" idle-subscribed
  run caddy-idle-25k caddy "" idle-subscribed --set connections=25000 --set connect_rate=1000
  run caddy-fanin-25k caddy "" fanin
  run caddy-fanin-12k caddy "" fanin --set rate=12.5
  run caddy-fanout-50k caddy "" fanout
  run caddy-fanout-25k caddy "" fanout --set rate=25
  run caddy-rooms caddy "" rooms
  run caddy-reconnect-storm caddy "" reconnect-storm
  on_target '/root/rig/target.sh stop'
}

# Follow-ups to the first pass: the log level's cost, and the conntrack
# table the marketplace image runs into (8192 entries on a 1 GB droplet).
followups() {
  ONLY=${1:-}
  # Docker loaded conntrack in the first pass; it stays in the path of
  # native runs too.
  on_target 'sysctl -w net.netfilter.nf_conntrack_max=262144 >/dev/null'
  RELAY_ENV=RUST_LOG=warn run warn-idle-subscribed native "" idle-subscribed
  RELAY_ENV=RUST_LOG=warn run warn-fanout-50k native "" fanout
  RELAY_ENV=RUST_LOG=warn run warn-fanin-12k native "" fanin --set rate=12.5
  RELAY_ENV=RUST_LOG=warn run warn-rooms native "" rooms
  run fanout-25k native "" fanout --set rate=25
  run ct-docker-idle-subscribed docker "" idle-subscribed
  run ct-caddy-idle-subscribed caddy "" idle-subscribed
  on_target '/root/rig/target.sh stop'
}

fetch() {
  mkdir -p "$LOCAL"
  "$RIG" fetch cb-load "$LOCAL/.."
  "$RIG" fetch cb-target "$LOCAL/.."
}

case "${1:-}" in
  setup) setup ;;
  runs) shift; runs "${1:-}" ;;
  followups) shift; followups "${1:-}" ;;
  fetch) fetch ;;
  *) sed -n '2,15p' "$0"; exit 2 ;;
esac
