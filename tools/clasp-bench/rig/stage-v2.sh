#!/usr/bin/env bash
# Stage V2: CLASP against other servers under the same load, measured by
# the same code (clasp-compare). cb-target (s-2vcpu-4gb) runs one server at
# a time; cb-load (c-4-intel) runs the load over the VPC.
#
#   stage-v2.sh setup             create both, build on cb-load, install
#   stage-v2.sh runs [SERVER...]  every scenario on every server (or those)
#   stage-v2.sh down              destroy cb-target and cb-load (only)
#
# MQTT: CLASP's MQTT port, Mosquitto, EMQX, NanoMQ. WebSocket: CLASP and
# Centrifugo. Results: tools/clasp-bench/results/<date>-v2/<server>/
# <scenario>.json from clasp-compare and <scenario>.samples.jsonl with the
# server's memory and CPU (servers.sh sample) before connecting and at the
# start, middle and end of the measured window. A run whose steal is over
# 10% of the target's CPU is run again once, as <scenario>-again.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
RIG=$HERE/rig.sh
STAGE=${STAGE:-$(date +%Y-%m-%d)-v2}
LOCAL=$ROOT/tools/clasp-bench/results/$STAGE
HOURS=${HOURS:-3}
COMPARE=/root/clasp/target/release/clasp-compare
SERVERS=(clasp-mqtt mosquitto emqx nanomq clasp-ws centrifugo)

on_target() { "$RIG" ssh cb-target "$@"; }
on_load() { "$RIG" ssh cb-load "$@"; }

setup() {
  "$RIG" up cb-target s-2vcpu-4gb "$HOURS" >/dev/null &
  "$RIG" up cb-load c-4-intel "$HOURS" >/dev/null &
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
  on_target 'bash /root/rig/servers.sh setup' >/dev/null &
  on_load 'bash /root/rig/build.sh' 2>&1 | tail -3
  wait
  "$RIG" ssh cb-load "cat /root/bin/clasp-relay" | "$RIG" ssh cb-target 'mkdir -p /root/bin && cat >/root/bin/clasp-relay && chmod +x /root/bin/clasp-relay'
  mkdir -p "$LOCAL"
  on_target 'cat /root/cfg/images.txt' >"$LOCAL/versions.txt" 2>&1 || true
  on_target '/root/rig/sysinfo.sh' >"$LOCAL/target-sysinfo.json" 2>/dev/null || true
  on_load '/root/rig/sysinfo.sh' >"$LOCAL/load-sysinfo.json" 2>/dev/null || true
  cat "$LOCAL/versions.txt"
}

url_of() {
  local tpriv=$1
  case "$2" in
    clasp-ws) echo "ws://$tpriv:7330" ;;
    centrifugo) echo "ws://$tpriv:8000/connection/websocket" ;;
    *) echo "mqtt://$tpriv:1883" ;;
  esac
}

proto_of() {
  case "$1" in
    clasp-ws) echo clasp ;;
    centrifugo) echo centrifugo ;;
    *) echo mqtt ;;
  esac
}

# run SERVER NAME CONNECTIONS CONNECT_RATE WARMUP SECS ARGS...
run() {
  local server=$1 name=$2 conns=$3 crate=$4 warm=$5 secs=$6
  shift 6
  local tpriv dir=/root/results/$STAGE/$server out=$LOCAL/$server
  tpriv=$("$RIG" ip cb-target private)
  mkdir -p "$out"
  on_target "bash /root/rig/servers.sh start $server" || { echo "   $server did not start"; return 1; }
  local samples=$out/$name.samples.jsonl
  : >"$samples"
  on_target "bash /root/rig/servers.sh sample $server" >>"$samples"
  # The load runs in the foreground of an ssh that runs in the background
  # here (a detached remote process still holds the ssh open).
  on_load "mkdir -p $dir && ulimit -n 1048576 && $COMPARE --proto $(proto_of "$server") \
    --url $(url_of "$tpriv" "$server") --connections $conns --connect-rate $crate \
    --warmup-secs $warm --secs $secs $* --out $dir/$name.json >$dir/$name.txt 2>&1" </dev/null &
  local load=$!
  # The window starts after connecting, 2 s for subscriptions and the
  # warmup; sample at its start, middle and end.
  local start
  start=$(python3 -c "print($conns / $crate + 2 + $warm)")
  sleep "$start"
  on_target "bash /root/rig/servers.sh sample $server" >>"$samples"
  sleep "$(python3 -c "print($secs / 2)")"
  on_target "bash /root/rig/servers.sh sample $server" >>"$samples"
  sleep "$(python3 -c "print($secs / 2)")"
  on_target "bash /root/rig/servers.sh sample $server" >>"$samples"
  wait "$load" || true
  on_load "cat $dir/$name.json" >"$out/$name.json" 2>/dev/null || true
  on_load "tail -1 $dir/$name.txt" | sed "s/^/   $server $name: /"
  python3 - "$samples" <<'PY'
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1])]
a, b = rows[1], rows[-1]
total = b["host_total"] - a["host_total"]
steal = (b["host_steal"] - a["host_steal"]) / total if total else 0
sys.exit(3 if steal > 0.10 else 0)
PY
}

scenarios() {
  local server=$1 again=${2:-}
  # name connections connect_rate warmup secs args
  while read -r name conns crate warm secs args; do
    [ -z "$name" ] && continue
    echo "== $server $name"
    if [ -s "$LOCAL/$server/$name.json" ]; then
      echo "   done before, kept"
      continue
    fi
    local rc=0
    # ssh reads stdin, which is this list: give the run none.
    # shellcheck disable=SC2086
    run "$server" "$name$again" "$conns" "$crate" "$warm" "$secs" $args </dev/null || rc=$?
    if [ "$rc" -eq 3 ] && [ -z "$again" ]; then
      echo "   steal over 10%: once more"
      # shellcheck disable=SC2086
      run "$server" "$name-again" "$conns" "$crate" "$warm" "$secs" $args </dev/null || true
    fi
  done <<'LIST'
idle-20k     20000 1000 5 20 --kind idle --rate 0
fanout-50k   1001  1000 5 30 --kind fanout --rate 50
fanout-100k  1001  1000 5 30 --kind fanout --rate 100
rooms-1k     5000  1000 5 30 --kind rooms --room 50 --rate 0.2
rooms-5k     5000  1000 5 30 --kind rooms --room 50 --rate 1
fanin-25k    1001  1000 5 30 --kind fanin --rate 25
LIST
}

runs() {
  local list=("$@")
  [ ${#list[@]} -eq 0 ] && list=("${SERVERS[@]}")
  for server in "${list[@]}"; do scenarios "$server"; done
  on_target 'bash /root/rig/servers.sh stop'
}

down() {
  "$RIG" down cb-target
  "$RIG" down cb-load
}

case "${1:-}" in
  setup) setup ;;
  runs) shift; runs "$@" ;;
  down) down ;;
  *) sed -n '2,17p' "$0"; exit 2 ;;
esac
