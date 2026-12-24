#!/usr/bin/env bash
# Stage D: the cluster tests (C6). Runs from this machine and drives:
#   cb-nats-1..3   s-2vcpu-4gb, a three-server NATS 2.11 JetStream cluster
#   cb-pod-1..N    s-1vcpu-1gb, one relay each (--state-backend kv, Redis
#                  presence), as docs/deployment/cluster.md describes
#   cb-load        the load droplet of stage A: clasp-bench, HAProxy, Redis
#
#   stage-d.sh build        rebuild the bench and relay on cb-load at HEAD
#   stage-d.sh deploy       put that relay on every pod and restart them
#   stage-d.sh setup        create the NATS servers and pods, start them all
#   stage-d.sh runs [NAME]  scaling runs and every fault test (or one)
#   stage-d.sh fetch        copy results here
#
# Fault tests run the bench with rejoin on and a line per second, inject
# the fault 30 s into the measured window, and write faults.jsonl (when the
# fault started and healed, unix seconds) and converge.json (how long a
# value written elsewhere during the fault took to reach the faulted side).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
RIG=$HERE/rig.sh
STAGE=${STAGE:-$(date +%Y-%m-%d)-d}
LOCAL=$ROOT/tools/clasp-bench/results/$STAGE
PODS=${PODS:-5}
HOURS=${HOURS:-3}
STATE=$ROOT/.internal/rig

pods() { seq -f 'cb-pod-%g' 1 "$PODS"; }
priv() { "$RIG" ip "$1" private; }
pod_url() { echo "ws://$(priv "$1"):7330"; }
on() { local host=$1; shift; "$RIG" ssh "$host" "$@"; }

# build: the bench and relay at this checkout's HEAD, built on cb-load.
build() {
  local src
  "$RIG" extend cb-load "$HOURS"
  src=$(mktemp -d)
  git -C "$ROOT" archive --format=tar HEAD | gzip >"$src/src.tar.gz"
  git -C "$ROOT" rev-parse HEAD >"$src/COMMIT"
  (cd "$src" && gzip -dc src.tar.gz >src.tar && tar -rf src.tar COMMIT && gzip -f src.tar)
  "$RIG" put cb-load "$src/src.tar.gz" /root/src.tar.gz
  rm -rf "$src"
  for f in "$HERE"/remote/*.sh; do "$RIG" put cb-load "$f" "/root/rig/$(basename "$f")"; done
  on cb-load 'bash /root/rig/build.sh' 2>&1 | tail -3
}

# deploy: the relay built on cb-load onto every pod, restarting each.
deploy() {
  local host
  for host in $(pods); do
    on cb-load 'cat /root/bin/clasp-relay' | on "$host" 'cat >/root/bin/clasp-relay.new && chmod +x /root/bin/clasp-relay.new && mv /root/bin/clasp-relay.new /root/bin/clasp-relay'
    "$RIG" put "$host" "$HERE/remote/pod.sh" /root/rig/pod.sh
    on "$host" "/root/rig/pod.sh start $host" >/dev/null
  done
  on cb-pod-1 '/root/bin/clasp-relay --version'
}

setup() {
  [ -f "$STATE/nats-password" ] || openssl rand -hex 24 >"$STATE/nats-password"
  chmod 600 "$STATE/nats-password"
  local password host
  password=$(cat "$STATE/nats-password")
  "$RIG" extend cb-load "$HOURS"
  for host in cb-nats-1 cb-nats-2 cb-nats-3; do
    "$RIG" up "$host" s-2vcpu-4gb "$HOURS" >/dev/null &
  done
  for host in $(pods); do "$RIG" up "$host" s-1vcpu-1gb "$HOURS" >/dev/null & done
  wait
  local conf
  conf=$(mktemp)
  on cb-load 'cat /root/clasp/deploy/relay/config/nats-cluster.conf' >"$conf"
  local nats_ips=() i
  for i in 1 2 3; do nats_ips+=("$(priv cb-nats-$i)"); done
  for i in 1 2 3; do
    (
      on "cb-nats-$i" 'mkdir -p /root/rig'
      "$RIG" put "cb-nats-$i" "$conf" /root/nats-cluster.conf
      "$RIG" put "cb-nats-$i" "$HERE/remote/nats.sh" /root/rig/nats.sh
      # shellcheck disable=SC2029
      on "cb-nats-$i" "CLASP_NATS_PASSWORD=$password /root/rig/nats.sh setup n$i ${nats_ips[*]}"
    ) &
  done
  wait
  rm -f "$conf"
  for i in 1 2 3; do on "cb-nats-$i" '/root/rig/nats.sh start'; done
  local pod_ips=() load_ip
  for host in $(pods); do pod_ips+=("$(priv "$host")"); done
  load_ip=$(priv cb-load)
  "$RIG" put cb-load "$HERE/remote/lb.sh" /root/rig/lb.sh
  on cb-load "/root/rig/lb.sh setup ${pod_ips[*]}"
  local nats_url
  nats_url=$(printf 'nats://%s:4222,' "${nats_ips[@]}")
  nats_url=${nats_url%,}
  local env
  env=$(mktemp)
  cat >"$env" <<ENV
NATS_URL=$nats_url
NATS_USER=relay
NATS_PASSWORD=$password
REDIS_URL=redis://$load_ip:6379
EXTRA="--state-backend kv --kv-replicas 3"
ENV
  for host in $(pods); do
    (
      on "$host" 'mkdir -p /root/rig /root/bin /root/results'
      "$RIG" put "$host" "$HERE/remote/pod.sh" /root/rig/pod.sh
      "$RIG" put "$host" "$env" /root/pod.env
      on "$host" 'chmod 600 /root/pod.env'
      on cb-load 'cat /root/bin/clasp-relay' | on "$host" 'cat >/root/bin/clasp-relay && chmod +x /root/bin/clasp-relay'
    ) &
  done
  wait
  rm -f "$env"
  for host in $(pods); do on "$host" "/root/rig/pod.sh start $host"; done
  mkdir -p "$LOCAL"
  on cb-nats-1 'curl -s localhost:8222/jsz' >"$LOCAL/jsz-at-start.json" || true
  echo "cluster up: 3 NATS, $PODS pods"
}

# bench NAME "URLS JSON" [--set ...]: a rooms run of params; prints nothing,
# leaves result.json and intervals.jsonl in /root/results/$STAGE/NAME.
bench() {
  local name=$1 urls=$2
  shift 2
  local dir=/root/results/$STAGE/$name
  on cb-load "mkdir -p $dir && ulimit -n 1048576 && /root/bin/clasp-bench run \
    /root/clasp/tools/clasp-bench/scenarios/rooms.json --set signal=param \
    --set 'urls=$urls' --set report_every_secs=1 --set intervals_path=$dir/intervals.jsonl \
    --set connect_rate=2000 $* --out $dir/result.json 2>$dir/stderr.txt; tail -1 $dir/stderr.txt"
}

urls_of() {  # urls_of HOST...: a JSON list of their relay URLs
  local out="[" host
  for host in "$@"; do out="$out\"$(pod_url "$host")\","; done
  echo "${out%,}]"
}

lb_urls() { echo '["ws://127.0.0.1:8080"]'; }

# ONLY is one run name or several separated by spaces.
skip() { [ -n "${ONLY:-}" ] && [[ " $ONLY " != *" $1 "* ]]; }

scaling() {
  local k list
  for k in 1 2 "$PODS"; do
    skip "scale-$k" && continue
    list=$(urls_of $(seq -f 'cb-pod-%g' 1 "$k"))
    echo "== scale-$k"
    bench "scale-$k" "$list" --set connections=$((2000 * k)) --set duration_secs=60
  done
}

mark() {  # mark DIR EVENT: a line in faults.jsonl, unix seconds
  mkdir -p "$1"
  printf '{"event":"%s","t":%s}\n' "$2" "$(python3 -c 'import time; print(round(time.time(), 2))')" >>"$1/faults.jsonl"
}

# converge DIR NAME WRITE_HOST READ_HOST: write on one pod (during the
# fault), then after the heal time how long another pod takes to have it.
converge_write() {
  on cb-load "/root/bin/clasp-bench set $(pod_url "$3") /bench/conv/$2 $4" ||
    echo "   write during the fault refused"
}
converge_read() {
  on cb-load "/root/bin/clasp-bench get $(pod_url "$3") /bench/conv/$2 --until $4 --timeout 30" \
    >>"$1/converge.jsonl" || true
}

# fault NAME URLS ACTION...: a 120 s run; ACTION runs 30 s into it.
fault_run() {
  local name=$1 urls=$2
  shift 2
  skip "$name" && return 0
  local dir=$LOCAL/$name
  rm -rf "$dir"
  mkdir -p "$dir"
  echo "== $name"
  bench "$name" "$urls" --set connections=$((2000 * PODS)) --set duration_secs=120 \
    --set warmup_secs=10 --set rejoin=true --set storm_spread_secs=1 &
  local running=$!
  # Ramp (2000/s) plus warmup, then 30 s of steady traffic.
  sleep $((2000 * PODS / 2000 + 10 + 30))
  "$@" "$dir"
  wait "$running" || true
}

# The fault actions. Each gets the local result dir last.
kill_pod() {
  local dir=$1
  mark "$dir" kill
  on cb-pod-1 '/root/rig/pod.sh kill'
  sleep 30
  on cb-pod-1 '/root/rig/pod.sh start cb-pod-1'
  mark "$dir" restarted
}

rolling() {
  local dir=$1 host
  for host in $(pods); do
    mark "$dir" "term $host"
    on "$host" '/root/rig/pod.sh term'
    on "$host" "/root/rig/pod.sh start $host"
    mark "$dir" "back $host"
    sleep 5
  done
}

nats_kill() {
  local dir=$1 value=$RANDOM
  mark "$dir" kill
  on cb-nats-1 '/root/rig/nats.sh kill'
  sleep 5
  converge_write "$dir" nats-kill cb-pod-1 "$value"
  sleep 25
  on cb-nats-1 '/root/rig/nats.sh start'
  mark "$dir" restarted
  local host
  for host in $(pods); do converge_read "$dir" nats-kill "$host" "$value"; done
}

cut_pod() {  # cut_pod SECS DIR
  local secs=$1 dir=$2 value=$RANDOM
  mark "$dir" cut
  on cb-pod-2 "nohup /root/rig/pod.sh cut $secs </dev/null >/dev/null 2>&1 &"
  sleep $((secs / 2 > 1 ? secs / 2 : 1))
  converge_write "$dir" "cut-$secs" cb-pod-1 "$value"
  sleep $((secs - secs / 2))
  mark "$dir" healed
  converge_read "$dir" "cut-$secs" cb-pod-2 "$value"
}
cut_5() { cut_pod 5 "$1"; }
cut_60() { cut_pod 60 "$1"; }

nats_split() {
  local dir=$1 value=$RANDOM
  local n1 n2 n3
  n1=$(priv cb-nats-1)
  n2=$(priv cb-nats-2)
  n3=$(priv cb-nats-3)
  mark "$dir" split
  on cb-nats-3 "/root/rig/nats.sh isolate $n1 $n2"
  sleep 10
  converge_write "$dir" split cb-pod-1 "$value"
  sleep 20
  on cb-nats-3 '/root/rig/nats.sh heal'
  mark "$dir" healed
  local host
  for host in $(pods); do converge_read "$dir" split "$host" "$value"; done
  : "$n3"
}

redis_down() {
  local dir=$1
  mark "$dir" stop
  on cb-load '/root/rig/lb.sh redis-stop'
  sleep 30
  on cb-load '/root/rig/lb.sh redis-start'
  mark "$dir" started
}

slow_pod() {
  local dir=$1
  mark "$dir" slow
  on cb-pod-3 '/root/rig/pod.sh slow 30 10'
  mark "$dir" normal
}

skew_pod() {
  local dir=$1 value=$RANDOM
  mark "$dir" skew
  on cb-pod-4 "nohup /root/rig/pod.sh skew 40 30 </dev/null >/dev/null 2>&1 &"
  sleep 10
  converge_write "$dir" skew cb-pod-4 "$value"
  converge_read "$dir" skew cb-pod-1 "$value"
  sleep 30
  mark "$dir" restored
}

storm() {
  skip storm && return 0
  local dir=/root/results/$STAGE/storm
  echo "== storm"
  on cb-load "mkdir -p $dir && ulimit -n 1048576 && /root/bin/clasp-bench run \
    /root/clasp/tools/clasp-bench/scenarios/reconnect-storm.json \
    --set 'urls=$(lb_urls)' --set connections=$((2000 * PODS)) --set connect_rate=2000 \
    --set report_every_secs=1 --set intervals_path=$dir/intervals.jsonl \
    --out $dir/result.json 2>$dir/stderr.txt; tail -1 $dir/stderr.txt"
}

runs() {
  ONLY=${1:-${ONLY:-}}
  local all lb
  all=$(urls_of $(pods))
  lb=$(lb_urls)
  scaling
  fault_run pod-kill "$lb" kill_pod
  fault_run rolling-upgrade "$lb" rolling
  fault_run nats-kill "$all" nats_kill
  fault_run cut-5s "$all" cut_5
  fault_run cut-60s "$all" cut_60
  fault_run nats-split "$all" nats_split
  fault_run redis-down "$all" redis_down
  fault_run slow-pod "$all" slow_pod
  fault_run clock-skew "$all" skew_pod
  storm
}

fetch() {
  mkdir -p "$LOCAL"
  "$RIG" fetch cb-load "$LOCAL/.."
  local host
  for host in $(pods); do
    # The relay logs to stdout, which journald files at info whatever the
    # line's level, so `journalctl -p warning` finds nothing: match the level.
    on "$host" "journalctl -u clasp-relay --no-pager -o cat | grep -E 'WARN|ERROR' | tail -300" >"$LOCAL/$host-warnings.txt" 2>/dev/null || true
  done
  on cb-nats-1 'curl -s localhost:8222/jsz' >"$LOCAL/jsz-at-end.json" || true
}

case "${1:-}" in
  setup) setup ;;
  build) build ;;
  deploy) deploy ;;
  runs) shift; runs "${1:-}" ;;
  fetch) fetch ;;
  *) sed -n '2,16p' "$0"; exit 2 ;;
esac
