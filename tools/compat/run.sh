#!/usr/bin/env bash
# Cross-version check: the published 4.x clients and the current ones,
# each against a 4.5 relay and the current relay. See README.md.
#
#   run.sh OLD_RELAY NEW_RELAY
#
# OLD_RELAY and NEW_RELAY are clasp-relay binaries. Fetches @clasp-to/core
# 3.3.2, 4.0.3, 4.3.1 and 4.3.2, @clasp-to/sdk 4.5.0 and clasp-to 4.2.0 into a scratch
# directory, builds the current JS client and both Rust checks, and prints
# one line per check. Then relay-upgrade.sh runs the old relay and the new
# one on the same data.
set -euo pipefail
OLD=${1:?old relay binary}
NEW=${2:?new relay binary}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
WORK=${WORK:-$(mktemp -d)}
PORT=${PORT:-17500}

# Published JS clients that apps still pin, for the legacy checks.
LEGACY="3.3.2 4.0.3 4.3.1 4.3.2"
for v in $LEGACY; do
  mkdir -p "$WORK/core-$v"
  (cd "$WORK/core-$v" && npm pack -q "@clasp-to/core@$v" >/dev/null && tar xzf "clasp-to-core-$v.tgz" &&
    cd package && npm install -q --omit=dev >/dev/null)
done
python3 -m venv "$WORK/py42" && "$WORK/py42/bin/pip" install -q clasp-to==4.2.0
python3 -m venv "$WORK/py-current" && "$WORK/py-current/bin/pip" install -q "$ROOT/bindings/python"
(cd "$ROOT/bindings/js/packages/clasp-core" && npm run -s build >/dev/null)
# The published SDK 4.5.0 as npm installs it today, and with the current
# core in place of the one npm chose, as it will once that is released.
mkdir -p "$WORK/sdk-4.5.0"
(cd "$WORK/sdk-4.5.0" && echo '{"private":true}' >package.json &&
  npm install -q --no-audit --no-fund @clasp-to/sdk@4.5.0 >/dev/null)
cp -R "$WORK/sdk-4.5.0" "$WORK/sdk-core-now"
rm -rf "$WORK/sdk-core-now/node_modules/@clasp-to/core"
mkdir -p "$WORK/sdk-core-now/node_modules/@clasp-to/core"
cp -R "$ROOT/bindings/js/packages/clasp-core/package.json" "$ROOT/bindings/js/packages/clasp-core/dist" \
  "$WORK/sdk-core-now/node_modules/@clasp-to/core/"
for p in rust-4.5 rust-current; do
  (cd "$HERE/$p" && CARGO_TARGET_DIR="$WORK/target-$p" cargo build -q)
done

JS43=$WORK/core-4.3.2/package/dist/index.mjs
JSNOW=$ROOT/bindings/js/packages/clasp-core/dist/index.mjs
for relay in old new; do
  bin=$OLD; [ "$relay" = new ] && bin=$NEW
  RUST_LOG=warn "$bin" --host 127.0.0.1 --ws-port "$PORT" >"$WORK/relay-$relay.log" 2>&1 &
  pid=$!
  sleep 2
  url=ws://127.0.0.1:$PORT
  {
    node "$HERE/js-compat.mjs" "$JS43" "$url" "js-4.3.2-$relay" | tail -1
    node "$HERE/js-compat.mjs" "$JSNOW" "$url" "js-current-$relay" | tail -1
    "$WORK/py42/bin/python" "$HERE/py_compat.py" "$url" "py-4.2.0-$relay" | tail -1
    "$WORK/py-current/bin/python" "$HERE/py_compat.py" "$url" "py-current-$relay" | tail -1
    "$WORK/py42/bin/python" "$HERE/py_legacy.py" "$url" "py-legacy-4.2.0-$relay" | tail -1
    "$WORK/py-current/bin/python" "$HERE/py_legacy.py" "$url" "py-legacy-now-$relay" | tail -1
    "$WORK/target-rust-4.5/debug/rs-compat" "$url" "rust-4.5.0-$relay" | tail -1
    "$WORK/target-rust-current/debug/rs-compat" "$url" "rust-current-$relay" | tail -1
    for v in $LEGACY; do
      node "$HERE/legacy-compat.mjs" "$WORK/core-$v/package/dist/index.mjs" "$url" "legacy-$v-$relay" | tail -1
    done
    node "$HERE/legacy-compat.mjs" "$JSNOW" "$url" "legacy-current-$relay" | tail -1
    node "$HERE/sdk-compat.mjs" "$WORK/sdk-4.5.0/node_modules" "$url" "sdk-4.5.0-$relay" | tail -1
    node "$HERE/sdk-compat.mjs" "$WORK/sdk-core-now/node_modules" "$url" "sdk+core-now-$relay" | tail -1
  } >>"$WORK/results.jsonl" 2>>"$WORK/stderr.txt" || true
  kill "$pid"
  wait "$pid" 2>/dev/null || true
done

python3 - "$WORK/results.jsonl" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    d = json.loads(line)
    for r in d["results"]:
        mark = "ok  " if r["ok"] else "FAIL"
        print(f'{d["label"]:22} {mark} {r["name"]}  {r["detail"][:90] if not r["ok"] or "missing" in r["name"] else ""}')
PY
echo "upgrade, old relay to new relay, on the same files:"
"$HERE/relay-upgrade.sh" "$OLD" "$NEW" "$JSNOW" | sed 's/^/  /' || true
echo "work dir: $WORK"
