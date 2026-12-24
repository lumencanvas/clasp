#!/usr/bin/env bash
# Two relays on a local NATS (one server, or three with CLUSTER=1) and the
# rooms param scenario across both: the cluster tests of stage D without
# droplets. Needs nats-server on PATH, the relay built with
# `cargo build --release --features full` in deploy/relay, and clasp-bench
# built (`cargo build -p clasp-bench`). Extra arguments go to both relays.
#
#   local-cluster.sh --state-backend kv --kv-replicas 1
#   CLUSTER=1 local-cluster.sh --state-backend kv --kv-replicas 3
#   GAP=8 RUNS="10 30" local-cluster.sh --state-backend kv --param-cache-keep 1
#
# CONNS, ROOM, RATE: clients, room size, SETs per second per client.
# RUNS: run lengths in seconds, run one after another on the same NATS, so
# a later run meets what earlier ones left in the buckets; GAP: seconds
# between them. KEEP=1 keeps $WORK (logs, NATS data). Ports 14221-14223, 16221-16223, 17331-17332, 17361-17362;
# the first NATS server serves monitoring on 8222
# (`curl -s 'localhost:8222/jsz?streams=true'`).
set -uo pipefail
ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
WORK=${WORK:-$(mktemp -d)}
RELAY=$ROOT/deploy/relay/target/release/clasp-relay
BENCH=$ROOT/target/debug/clasp-bench
mkdir -p "$WORK"
NATS=()
if [ "${CLUSTER:-0}" = 1 ]; then
  routes=nats://127.0.0.1:16221,nats://127.0.0.1:16222,nats://127.0.0.1:16223
  for n in 1 2 3; do
    mon=(); [ "$n" = 1 ] && mon=(-m 8222)
    nats-server -js -p $((14220 + n)) ${mon[@]+"${mon[@]}"} -sd "$WORK/js$n" -n "n$n" --cluster_name bench \
      --cluster nats://127.0.0.1:$((16220 + n)) --routes "$routes" >"$WORK/nats$n.log" 2>&1 &
    NATS+=($!)
  done
  sleep 4
else
  nats-server -js -p 14221 -m 8222 -sd "$WORK/js" >"$WORK/nats.log" 2>&1 &
  NATS+=($!)
  sleep 1
fi
pids=()
for i in 1 2; do
  RUST_LOG=warn "$RELAY" --host 127.0.0.1 --ws-port $((17330 + i)) --health-port $((17360 + i)) \
    --name "p$i" --pod-id "p$i" --nats-url nats://127.0.0.1:$((14220 + i)) --max-sessions 0 "$@" \
    >"$WORK/relay-$i.log" 2>&1 &
  pids+=($!)
done
for i in 1 2; do
  for _ in $(seq 100); do curl -fsS -o /dev/null "http://127.0.0.1:$((17360 + i))/readyz" 2>/dev/null && break; sleep 0.1; done
done
for SECS in ${RUNS:-${SECS:-20}}; do
sleep "${GAP:-0}"
"$BENCH" run "$ROOT/tools/clasp-bench/scenarios/rooms.json" \
  --set 'urls=["ws://127.0.0.1:17331","ws://127.0.0.1:17332"]' \
  --set connections=${CONNS:-400} --set room_size=${ROOM:-10} --set rate=${RATE:-2} --set signal=param \
  --set warmup_secs=5 --set duration_secs=$SECS --out "$WORK/result.json" 2>&1 | tail -1 | cut -c1-300
python3 -c "
import json; t=json.load(open('$WORK/result.json'))['traffic']
print('secs', $SECS, 'expected', t['expected'], 'delivered', t['delivered'], 'reordered', t['reordered'], 'gaps', t['gaps'], 'repeated', t.get('repeated'), 'earlier', t.get('from_earlier_runs'))"
done
kill "${pids[@]}" "${NATS[@]}" 2>/dev/null
wait 2>/dev/null
if [ "${KEEP:-0}" = 1 ]; then echo "kept $WORK"; else rm -rf "$WORK"; fi
