#!/usr/bin/env bash
# Benchmark droplets on DigitalOcean. Every droplet made here is named
# `cb-*`, tagged `clasp-bench`, and has a lifetime: a guard process on this
# machine destroys it when that runs out, after copying its results, even
# if nobody is watching. Nothing here touches any other droplet.
#
#   rig.sh up NAME SIZE HOURS     create, wait for SSH, start the guard
#   rig.sh extend NAME HOURS      give it HOURS more from now
#   rig.sh ip NAME [private]      its public (default) or VPC address
#   rig.sh ssh NAME [COMMAND]     a shell or a command on it, as root
#   rig.sh put NAME FILE DEST     copy a file to it
#   rig.sh fetch NAME DIR         copy its /root/results into DIR
#   rig.sh status                 droplets, age, time left, cost so far
#   rig.sh down [NAME]            fetch results and destroy one, or all
#   rig.sh guard                  (started by up) destroys what has expired
#   rig.sh start-guard            start it in the background if it is not
#
# Every create and destroy goes to the ledger, .internal/rig/ledger.tsv.
# DigitalOcean bills per second (at least 60 s or $0.01) from create to
# destroy; a powered-off droplet still bills, so only destroying stops it.
set -euo pipefail

TAG=clasp-bench
REGION=${RIG_REGION:-sfo3}
IMAGE=${RIG_IMAGE:-ubuntu-24-04-x64}
KEY=${RIG_SSH_KEY:-$HOME/.ssh/id_ed25519}
HERE=${RIG_HOME:-$(cd "$(dirname "$0")" && pwd)}
ROOT=$(git -C "$HERE" rev-parse --show-toplevel)
STATE=$ROOT/.internal/rig
LEDGER=$STATE/ledger.tsv
EXPIRY=$STATE/expiry.tsv
KNOWN_HOSTS=$STATE/known_hosts
RESULTS=${RIG_RESULTS:-$STATE/results}
mkdir -p "$STATE" "$RESULTS"
touch "$EXPIRY"

# List prices in USD per hour (doctl compute size list, 2026-12-16).
price() {
  case "$1" in
    s-1vcpu-1gb) echo 0.00893 ;;
    s-1vcpu-2gb) echo 0.01786 ;;
    s-2vcpu-4gb) echo 0.03571 ;;
    s-4vcpu-8gb) echo 0.07143 ;;
    c-2) echo 0.0625 ;;
    c-4) echo 0.125 ;;
    c-8) echo 0.25 ;;
    c-16) echo 0.5 ;;
    # sfo3 has CPU-Optimized only as Premium Intel.
    c-4-intel) echo 0.1622 ;;
    c-8-intel) echo 0.3244 ;;
    c-16-intel) echo 0.6503 ;;
    s-8vcpu-16gb) echo 0.14286 ;;
    *) echo "rig: no price for size $1; add it to price()" >&2; return 1 ;;
  esac
}

note() { printf '%s\t%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$*" >>"$LEDGER"; }

fingerprint() { ssh-keygen -E md5 -lf "$KEY.pub" | awk '{print $2}' | sed 's/^MD5://'; }

# The tagged droplets, one JSON object per line.
tagged() {
  doctl compute droplet list --tag-name "$TAG" -o json | python3 -c '
import json, sys
for d in json.load(sys.stdin) or []:
    # A droplet still being created has no addresses yet.
    nets = d.get("networks", {}).get("v4") or []
    ip = lambda kind: next((n["ip_address"] for n in nets if n["type"] == kind), "")
    print(json.dumps({"id": d["id"], "name": d["name"], "size": d["size_slug"],
                      "created": d["created_at"], "public": ip("public"), "private": ip("private")}))'
}

lookup() {  # lookup NAME FIELD
  tagged | python3 -c "
import json, sys
for line in sys.stdin:
    d = json.loads(line)
    if d['name'] == '$1':
        print(d['$2']); sys.exit(0)
sys.exit(1)" || { echo "rig: no droplet $1 tagged $TAG" >&2; return 1; }
}

expires() { awk -F'\t' -v n="$1" '$1 == n { e = $2 } END { print e }' "$EXPIRY"; }

# Several `up`s run at once and each rewrites the file, so changes to it
# hold a lock (mkdir is atomic; macOS has no flock). Without it one
# droplet's record was lost.
lock_expiry() {
  local tries=0
  until mkdir "$EXPIRY.lock" 2>/dev/null; do
    tries=$((tries + 1))
    [ "$tries" -lt 300 ] || { echo "rig: $EXPIRY.lock held for 30 s; remove it" >&2; exit 1; }
    sleep 0.1
  done
}
unlock_expiry() { rmdir "$EXPIRY.lock"; }

set_expiry() {  # set_expiry NAME UNIX
  local tmp
  lock_expiry
  tmp=$(mktemp)
  awk -F'\t' -v n="$1" '$1 != n' "$EXPIRY" >"$tmp"
  printf '%s\t%s\n' "$1" "$2" >>"$tmp"
  mv "$tmp" "$EXPIRY"
  unlock_expiry
}

forget() {
  local tmp
  lock_expiry
  tmp=$(mktemp)
  awk -F'\t' -v n="$1" '$1 != n' "$EXPIRY" >"$tmp"
  mv "$tmp" "$EXPIRY"
  unlock_expiry
}

SSH_OPTS=(-i "$KEY" -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$KNOWN_HOSTS"
  -o ConnectTimeout=10 -o ServerAliveInterval=30 -o LogLevel=ERROR)

ssh_to() {  # ssh_to NAME [COMMAND...]
  local ip
  ip=$(lookup "$1" public)
  shift
  ssh "${SSH_OPTS[@]}" "root@$ip" "$@"
}

cmd_put() {
  local ip
  ip=$(lookup "$1" public)
  scp -q "${SSH_OPTS[@]}" "$2" "root@$ip:$3"
}

cmd_fetch() {  # fetch NAME DIR
  local ip
  ip=$(lookup "$1" public) || return 0
  mkdir -p "$2"
  if ssh "${SSH_OPTS[@]}" "root@$ip" 'test -d /root/results' 2>/dev/null; then
    ssh "${SSH_OPTS[@]}" "root@$ip" 'tar -C /root/results -czf - .' | tar -C "$2" -xzf - &&
      echo "rig: results of $1 in $2" >&2
  fi
}

guard_running() {
  [ -f "$STATE/guard.pid" ] && kill -0 "$(cat "$STATE/guard.pid")" 2>/dev/null
}

start_guard() {
  guard_running && return 0
  # A copy, so editing this script cannot break a guard mid-run.
  # caffeinate keeps this machine from idle sleep while droplets bill.
  cp "$0" "$STATE/guard.sh"
  RIG_HOME=$HERE nohup caffeinate -i bash "$STATE/guard.sh" guard >>"$STATE/guard.log" 2>&1 &
  echo $! >"$STATE/guard.pid"
  echo "rig: guard started (pid $!, log $STATE/guard.log)" >&2
}

cmd_up() {
  local name=$1 size=$2 hours=$3
  case "$name" in cb-*) ;; *) echo "rig: names start with cb-" >&2; return 1 ;; esac
  price "$size" >/dev/null
  if tagged | grep -q "\"name\": \"$name\""; then
    echo "rig: $name exists already" >&2; return 1
  fi
  set_expiry "$name" $(($(date +%s) + $(python3 -c "print(int(float('$hours') * 3600))")))
  start_guard
  local id
  id=$(doctl compute droplet create "$name" --region "$REGION" --size "$size" \
    --image "$IMAGE" --ssh-keys "$(fingerprint)" --tag-names "$TAG" \
    --user-data-file "$HERE/cloud-init.yaml" --wait --format ID --no-header)
  note "create	$id	$name	$size	$(price "$size")/h	${hours}h"
  echo "rig: created $name ($size, id $id, ${hours} h); waiting for SSH" >&2
  for _ in $(seq 60); do
    if ssh_to "$name" 'cloud-init status --wait >/dev/null 2>&1; true' 2>/dev/null; then
      echo "$id"; return 0
    fi
    sleep 5
  done
  echo "rig: $name does not answer SSH; it bills until destroyed (rig.sh down $name)" >&2
  return 1
}

cmd_extend() {
  lookup "$1" id >/dev/null
  set_expiry "$1" $(($(date +%s) + $(python3 -c "print(int(float('$2') * 3600))")))
  note "extend	$1	${2}h from now"
  start_guard
}

cmd_status() {
  local now
  now=$(date -u +%s)
  tagged | EXPIRY="$EXPIRY" python3 -c "
import json, sys, datetime, os
prices = {$(for s in s-1vcpu-1gb s-1vcpu-2gb s-2vcpu-4gb s-4vcpu-8gb s-8vcpu-16gb c-2 c-4 c-8 c-16 c-4-intel c-8-intel c-16-intel; do printf '\"%s\": %s, ' "$s" "$(price $s)"; done)}
expiry = {}
for line in open(os.environ['EXPIRY']):
    if line.strip():
        name, when = line.rstrip('\n').split('\t')
        expiry[name] = int(when)
rate, total, rows = 0.0, 0.0, [json.loads(l) for l in sys.stdin]
for d in rows:
    created = datetime.datetime.strptime(d['created'], '%Y-%m-%dT%H:%M:%SZ').replace(tzinfo=datetime.timezone.utc)
    hours = ($now - created.timestamp()) / 3600
    p = prices.get(d['size'], 0)
    rate += p; total += hours * p
    left = (expiry[d['name']] - $now) / 3600 if d['name'] in expiry else float('nan')
    print(f\"{d['name']:<14} {d['size']:<12} up {hours:6.2f} h  left {left:6.2f} h  \${hours * p:7.3f}  {d['private']}\")
print(f'{len(rows)} droplet(s) tagged $TAG: \${rate:.3f}/h now, \${total:.3f} so far')
"
  if guard_running; then echo "guard: running (pid $(cat "$STATE/guard.pid"))"; else echo "guard: not running"; fi
}

destroy() {  # destroy NAME ID
  cmd_fetch "$1" "$RESULTS/$1" || true
  doctl compute droplet delete "$2" --force
  note "destroy	$2	$1"
  forget "$1"
}

cmd_down() {
  local rows
  rows=$(tagged)
  if [ -n "${1:-}" ]; then
    rows=$(printf '%s\n' "$rows" | grep "\"name\": \"$1\"" || true)
    [ -n "$rows" ] || { echo "rig: no droplet $1" >&2; return 1; }
  fi
  if [ -z "$rows" ]; then
    echo "rig: no droplet tagged $TAG; nothing is billing"; return 0
  fi
  if printf '%s\n' "$rows" | grep -v '"name": "cb-' | grep -q .; then
    echo "rig: a droplet tagged $TAG is not named cb-*; deleting nothing:" >&2
    printf '%s\n' "$rows" >&2; return 1
  fi
  cmd_status
  printf '%s\n' "$rows" | python3 -c 'import json,sys
for l in sys.stdin: d = json.loads(l); print(d["name"], d["id"])' |
    while read -r name id; do destroy "$name" "$id"; done
  for _ in $(seq 30); do
    if [ -n "${1:-}" ]; then
      tagged | grep -q "\"name\": \"$1\"" || { echo "rig: $1 destroyed"; return 0; }
    else
      [ -z "$(tagged)" ] && { echo "rig: all destroyed; nothing is billing"; return 0; }
    fi
    sleep 4
  done
  echo "rig: still listed after 2 minutes:" >&2; cmd_status >&2; return 1
}

cmd_guard() {
  echo "$(date -u +%FT%TZ) guard up"
  local empty=0
  while true; do
    local rows now
    now=$(date +%s)
    if ! rows=$(tagged 2>/dev/null); then sleep 60; continue; fi
    if [ -z "$rows" ]; then
      empty=$((empty + 1))
      if [ "$empty" -ge 10 ]; then echo "$(date -u +%FT%TZ) nothing tagged for 10 min; guard exits"; return 0; fi
    else
      empty=0
    fi
    printf '%s\n' "$rows" | python3 -c 'import json,sys
for l in sys.stdin:
    if l.strip(): d = json.loads(l); print(d["name"], d["id"], d["created"])' |
      while read -r name id created; do
        local until
        until=$(expires "$name")
        # No lifetime on record: two hours from creation.
        [ -n "$until" ] || until=$(($(date -j -u -f '%Y-%m-%dT%H:%M:%SZ' "$created" +%s) + 7200))
        if [ "$now" -ge "$until" ]; then
          echo "$(date -u +%FT%TZ) $name expired; destroying"
          destroy "$name" "$id" || echo "$(date -u +%FT%TZ) destroying $name failed; next round"
        fi
      done
    sleep 60
  done
}

case "${1:-}" in
  up) shift; cmd_up "$@" ;;
  extend) shift; cmd_extend "$@" ;;
  ip) if [ "${3:-}" = private ]; then lookup "$2" private; else lookup "$2" public; fi ;;
  ssh) shift; ssh_to "$@" ;;
  put) shift; cmd_put "$@" ;;
  fetch) shift; cmd_fetch "$@" ;;
  status) cmd_status ;;
  down) shift; cmd_down "${1:-}" ;;
  guard) cmd_guard ;;
  start-guard) start_guard ;;
  *) sed -n '2,20p' "$0"; exit 2 ;;
esac
