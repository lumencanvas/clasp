#!/usr/bin/env bash
# Stage C: the 72 h soak (V3) on its own pair of droplets, so it can run
# while other stages use cb-target and cb-load:
#   cb-soak        s-1vcpu-1gb, the relay (MODE: native or caddy)
#   cb-soak-load   LOAD_SIZE, two clasp-bench processes for the whole time
#
#   stage-c.sh setup   create both, copy the binaries from cb-load, start
#                      the relay, the target's monitor and the bench
#   stage-c.sh peek    the latest interval lines and target sample
#   stage-c.sh fetch   copy results here (also done before destroying)
#
# The load (set from the stage A numbers, at about half of what one
# droplet sustains so the soak tests staying power, not saturation):
#   rooms: ROOMS_CONNS clients in rooms of 50, each publishing events at
#          ROOMS_RATE/s (every event should arrive: a gap is a loss)
#   fanin: FANIN_PUBS publishers of params at FANIN_RATE/s to one reader
# Both write a line per minute; the target is sampled every 10 s. The
# fan-in starts once the rooms clients are in: with its params in state,
# every new client's WELCOME snapshot carries them all, and 20,000 clients
# connecting at once then OOM the relay (see the 2026-12-16 results).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
RIG=$HERE/rig.sh
STAGE_GIVEN=${STAGE:-}
STAGE=${STAGE:-$(date +%Y-%m-%d)-c}
LOCAL=$ROOT/tools/clasp-bench/results/$STAGE
SOAK_HOURS=${SOAK_HOURS:-72}
MODE=${MODE:-native}
LOAD_SIZE=${LOAD_SIZE:-s-2vcpu-4gb}
ROOMS_CONNS=${ROOMS_CONNS:-20000}
ROOMS_RATE=${ROOMS_RATE:-0.02}
FANIN_PUBS=${FANIN_PUBS:-500}
FANIN_RATE=${FANIN_RATE:-20}

on() { local host=$1; shift; "$RIG" ssh "$host" "$@"; }

launch() {
  local url=$1
  local dir=/root/results/$STAGE
  local secs
  secs=$(python3 -c "print(int($SOAK_HOURS * 3600))")
  on cb-soak "mkdir -p $dir && /root/rig/sysinfo.sh >$dir/target-sysinfo.json; nohup /root/rig/monitor.sh $dir/target.jsonl 10 </dev/null >/dev/null 2>&1 &"
  # The load droplet is sampled too: a stall seen by both bench processes
  # and not by the relay is then visibly the load droplet's (2026-12-16-c).
  on cb-soak-load "mkdir -p $dir && /root/rig/sysinfo.sh >$dir/load-sysinfo.json; ulimit -n 1048576;
    nohup /root/rig/monitor.sh $dir/load.jsonl 10 </dev/null >/dev/null 2>&1 &
    nohup /root/bin/clasp-bench run /root/clasp/tools/clasp-bench/scenarios/rooms.json \
      --set url=$url --set tls_accept_invalid_certs=true --set connections=$ROOMS_CONNS \
      --set rate=$ROOMS_RATE --set signal=event --set connect_rate=1000 --set warmup_secs=60 \
      --set duration_secs=$secs --set report_every_secs=60 \
      --set intervals_path=$dir/rooms-intervals.jsonl --set address_prefix=/soak \
      --out $dir/rooms-result.json </dev/null >$dir/rooms-stderr.txt 2>&1 &
    sleep 60
    nohup /root/bin/clasp-bench run /root/clasp/tools/clasp-bench/scenarios/fanin.json \
      --set url=$url --set tls_accept_invalid_certs=true --set connections=$FANIN_PUBS \
      --set rate=$FANIN_RATE --set signal=param --set warmup_secs=60 \
      --set duration_secs=$secs --set report_every_secs=60 \
      --set intervals_path=$dir/fanin-intervals.jsonl \
      --out $dir/fanin-result.json </dev/null >$dir/fanin-stderr.txt 2>&1 &
    sleep 2; pgrep -c clasp-bench"
}

# start: the relay, monitor and load on droplets that exist.
start() {
  local tpriv url dir=/root/results/$STAGE
  tpriv=$("$RIG" ip cb-soak private)
  case "$MODE" in
    caddy) url=wss://bench.test:443 ;;
    *) url=ws://$tpriv:7330 ;;
  esac
  on cb-soak-load "pkill clasp-bench; pkill -f '[r]ig/monitor'; rm -rf $dir; true"
  on cb-soak "pkill -f '[r]ig/monitor'; rm -rf $dir; /root/rig/target.sh start $MODE"
  launch "$url"
}

setup() {
  # Two more hours than the soak, for setup and fetching; the guard
  # destroys both then whatever happens.
  local life
  life=$(python3 -c "print($SOAK_HOURS + 2)")
  "$RIG" up cb-soak s-1vcpu-1gb "$life" >/dev/null &
  "$RIG" up cb-soak-load "$LOAD_SIZE" "$life" >/dev/null &
  wait
  local host
  for host in cb-soak cb-soak-load; do
    on "$host" 'mkdir -p /root/rig /root/bin /root/cfg /root/results /root/clasp/tools/clasp-bench/scenarios'
    for f in "$HERE"/remote/*.sh; do "$RIG" put "$host" "$f" "/root/rig/$(basename "$f")"; done
  done
  on cb-load 'cat /root/bin/clasp-relay' | on cb-soak 'cat >/root/bin/clasp-relay && chmod +x /root/bin/clasp-relay'
  on cb-load 'cat /root/bin/clasp-bench' | on cb-soak-load 'cat >/root/bin/clasp-bench && chmod +x /root/bin/clasp-bench'
  for f in rooms fanin; do
    "$RIG" put cb-soak-load "$ROOT/tools/clasp-bench/scenarios/$f.json" "/root/clasp/tools/clasp-bench/scenarios/$f.json"
  done
  on cb-soak '/root/rig/target.sh setup'
  local tpriv url
  tpriv=$("$RIG" ip cb-soak private)
  case "$MODE" in
    caddy) url=wss://bench.test:443; on cb-soak-load "echo '$tpriv bench.test' >>/etc/hosts" ;;
    *) url=ws://$tpriv:7330 ;;
  esac
  on cb-soak "/root/rig/target.sh start $MODE"
  launch "$url"
  echo "soak running for $SOAK_HOURS h ($MODE); droplets expire $life h from creation"
}

peek() {
  # A soak outlives the day it started on: without STAGE, the newest one.
  [ -n "$STAGE_GIVEN" ] ||
    STAGE=$(on cb-soak-load 'ls -t /root/results | grep -- "-c$" | head -n 1')
  local dir=/root/results/$STAGE
  on cb-soak-load "tail -n 1 $dir/rooms-intervals.jsonl; tail -n 1 $dir/fanin-intervals.jsonl; tail -n 1 $dir/load.jsonl 2>/dev/null; true"
  on cb-soak "tail -n 1 $dir/target.jsonl"
}

fetch() {
  mkdir -p "$LOCAL"
  "$RIG" fetch cb-soak-load "$LOCAL/.."
  "$RIG" fetch cb-soak "$LOCAL/.."
}

case "${1:-}" in
  setup) setup ;;
  start) start ;;
  peek) peek ;;
  fetch) fetch ;;
  *) sed -n '2,19p' "$0"; exit 2 ;;
esac
