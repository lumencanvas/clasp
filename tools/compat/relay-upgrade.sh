#!/usr/bin/env bash
# Upgrade check: a relay of one version with accounts and a snapshot, then
# a relay of the next on the same files, as an operator upgrades one.
#
#   relay-upgrade.sh OLD_RELAY NEW_RELAY [CLIENT_INDEX_MJS]
#
# The old relay registers an account and takes one param of each value
# type, then stops. The new relay starts with the same command line, which
# has --auth-port without an app config as the 4.5 Marketplace setup wrote
# it. The account must log in on the new relay and every param must be
# back; the old relay's token, which lived in its memory, is refused.
set -uo pipefail
OLD=${1:?old relay binary}
NEW=${2:?new relay binary}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
CLIENT=${3:-$ROOT/bindings/js/packages/clasp-core/dist/index.mjs}
DATA=$(mktemp -d)
trap 'rm -rf "$DATA"' EXIT

port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
WS=$(port) AUTH=$(port) HEALTH=$(port) RDV=$(port)
FLAGS=(--host 127.0.0.1 --ws-port "$WS" --auth-port "$AUTH" --auth-db "$DATA/auth.db"
  --persist "$DATA/state.json" --persist-interval 1 --health-port "$HEALTH")
wait_port() {
  for _ in $(seq 200); do nc -z 127.0.0.1 "$1" 2>/dev/null && return 0; sleep 0.05; done
  echo "port $1 never opened"; return 1
}
# A test account on a relay that exists only for this run.
auth() {
  curl -s -X POST "http://127.0.0.1:$AUTH/auth/$1" -H 'Content-Type: application/json' \
    -d '{"username":"upgrader","password":"upgrade-check-password"}'
}
token_of() { python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])'; }
params() { node "$HERE/relay-upgrade.mjs" "$CLIENT" "$@" 2>&1 | grep -v "ACK received"; return "${PIPESTATUS[0]}"; }
stop() { kill -TERM "$1"; wait "$1" 2>/dev/null; }

# 4.5 serves rendezvous on 7340 unless told otherwise.
"$OLD" "${FLAGS[@]}" --rendezvous-port "$RDV" >"$DATA/old.log" 2>&1 &
pid=$!
wait_port "$WS" && wait_port "$AUTH" || { cat "$DATA/old.log"; exit 1; }
OLD_TOKEN=$(auth register | token_of) || { echo "FAIL register on the old relay"; stop $pid; exit 1; }
params write "ws://127.0.0.1:$WS" "$OLD_TOKEN" || { echo "FAIL write on the old relay"; stop $pid; exit 1; }
sleep 2
stop $pid
echo "old relay wrote a snapshot of $(wc -c <"$DATA/state.json" | tr -d ' ') bytes"

"$NEW" "${FLAGS[@]}" >"$DATA/new.log" 2>&1 &
pid=$!
wait_port "$WS" && wait_port "$AUTH" || { cat "$DATA/new.log"; exit 1; }
grep -o "Restored [0-9]* params" "$DATA/new.log" | head -1
status=0
if NEW_TOKEN=$(auth login | token_of); then
  echo "ok   the account logs in on the new relay"
  params read "ws://127.0.0.1:$WS" "$NEW_TOKEN" || status=1
else
  echo "FAIL the account does not log in on the new relay"
  status=1
fi
if params read "ws://127.0.0.1:$WS" "$OLD_TOKEN" >/dev/null; then
  echo "FAIL the old relay's token is accepted"
  status=1
else
  echo "ok   the old relay's token is refused: the app logs in again"
fi
stop $pid
echo "new relay logged $(grep -c WARN "$DATA/new.log") warnings about the old command line"
exit $status
