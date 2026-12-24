#!/usr/bin/env bash
# On the target droplet: the servers the comparison (stage V2) runs, one at
# a time, each with its defaults except what the load needs (no connection
# cap, file limits, anonymous access). Docker ones use host networking, so
# no NAT and no connection tracking in the way.
#
#   servers.sh setup          sysctls, docker, mosquitto, images, configs
#   servers.sh start NAME     stop whatever runs, start NAME, wait for it
#   servers.sh sample NAME    JSON: NAME's RSS and CPU ticks, host CPU
#   servers.sh stop
#
# NAME: clasp-ws, clasp-mqtt, mosquitto, emqx, nanomq, centrifugo.
set -euo pipefail
BIN=/root/bin/clasp-relay
# Pinned where the tag is known; setup falls back to the newest image if a
# pin does not pull, and writes what it got to /root/cfg/images.txt.
EMQX=emqx/emqx:5.8.6
NANOMQ=emqx/nanomq:latest
CENTRIFUGO=centrifugo/centrifugo:v6
[ -f /root/cfg/images.env ] && . /root/cfg/images.env

apt_wait() {
  for _ in $(seq 150); do
    fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 || return 0
    sleep 2
  done
}

proc_of() {
  case "$1" in
    clasp-*) echo clasp-relay ;;
    emqx) echo beam.smp ;;
    *) echo "$1" ;;
  esac
}

port_of() {
  case "$1" in
    clasp-ws) echo 7330 ;;
    centrifugo) echo 8000 ;;
    *) echo 1883 ;;
  esac
}

stop_all() {
  for unit in clasp-relay bench-mosquitto; do
    systemctl stop "$unit" 2>/dev/null || true
    systemctl reset-failed "$unit" 2>/dev/null || true
  done
  docker rm -f emqx nanomq centrifugo >/dev/null 2>&1 || true
  pkill -x clasp-relay 2>/dev/null || true
  pkill -x mosquitto 2>/dev/null || true
  sleep 1
}

case "$1" in
  setup)
    cat >/etc/sysctl.d/99-clasp.conf <<'SYS'
net.core.somaxconn = 4096
net.core.rmem_max = 262144
net.core.wmem_max = 262144
net.ipv4.tcp_max_syn_backlog = 8192
fs.file-max = 2097152
SYS
    sysctl --system >/dev/null
    apt_wait
    export DEBIAN_FRONTEND=noninteractive
    apt-get -o DPkg::Lock::Timeout=300 update -q >/dev/null
    apt-get -o DPkg::Lock::Timeout=300 install -y -q docker.io mosquitto >/dev/null
    systemctl disable --now mosquitto >/dev/null 2>&1 || true
    systemctl enable --now docker >/dev/null
    mkdir -p /root/cfg
    docker pull -q "$EMQX" >/dev/null 2>&1 || { EMQX=emqx/emqx:latest; docker pull -q "$EMQX" >/dev/null; }
    docker pull -q "$NANOMQ" >/dev/null
    docker pull -q "$CENTRIFUGO" >/dev/null
    printf 'EMQX=%s\nNANOMQ=%s\nCENTRIFUGO=%s\n' "$EMQX" "$NANOMQ" "$CENTRIFUGO" >/root/cfg/images.env
    cat >/root/cfg/mosquitto.conf <<'CONF'
listener 1883 0.0.0.0
allow_anonymous true
max_connections -1
log_dest stdout
CONF
    # Anonymous clients may connect, subscribe and publish anywhere. No
    # wildcards in Centrifugo: the fan-in collector subscribes to each
    # publisher's channel, past the default limit of 128 per client.
    cat >/root/cfg/centrifugo.json <<'CONF'
{
  "client": { "insecure": true, "allowed_origins": ["*"], "channel_limit": 2048 },
  "log": { "level": "info" }
}
CONF
    {
      mosquitto -h 2>&1 | head -1
      docker image ls --format '{{.Repository}}:{{.Tag}} {{.ID}} {{.CreatedAt}}'
      docker run --rm "$CENTRIFUGO" centrifugo version 2>/dev/null || true
      docker run --rm "$NANOMQ" nanomq --version 2>/dev/null | head -2 || true
      $BIN --version
    } | tee /root/cfg/images.txt
    ;;
  start)
    name=$2
    stop_all
    case "$name" in
      clasp-ws | clasp-mqtt)
        extra=()
        [ "$name" = clasp-mqtt ] && extra=(--mqtt-port 1883)
        systemd-run --unit clasp-relay --property LimitNOFILE=1048576 \
          --setenv RUST_LOG=info --setenv LOG_FORMAT=json \
          "$BIN" --host 0.0.0.0 --ws-port 7330 --max-sessions 0 --name bench \
          --health-port 7360 "${extra[@]}" >/dev/null
        ;;
      mosquitto)
        systemd-run --unit bench-mosquitto --property LimitNOFILE=1048576 \
          /usr/sbin/mosquitto -c /root/cfg/mosquitto.conf >/dev/null
        ;;
      emqx)
        docker run -d --name emqx --network host --ulimit nofile=1048576:1048576 "$EMQX" >/dev/null
        ;;
      nanomq)
        docker run -d --name nanomq --network host --ulimit nofile=1048576:1048576 "$NANOMQ" >/dev/null
        ;;
      centrifugo)
        docker run -d --name centrifugo --network host --ulimit nofile=1048576:1048576 \
          -v /root/cfg/centrifugo.json:/centrifugo/config.json:ro "$CENTRIFUGO" \
          centrifugo --config /centrifugo/config.json >/dev/null
        ;;
      *) echo "servers: unknown $name" >&2; exit 2 ;;
    esac
    port=$(port_of "$name")
    for _ in $(seq 300); do
      if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        # EMQX opens its port before it is ready for a flood of clients.
        [ "$name" = emqx ] && sleep 10
        exit 0
      fi
      sleep 0.2
    done
    echo "servers: $name did not open port $port" >&2
    exit 1
    ;;
  sample)
    proc=$(proc_of "$2")
    rss=0
    ticks=0
    for pid in $(pgrep -x "$proc"); do
      r=$(awk '/^VmRSS/ {print $2}' "/proc/$pid/status" 2>/dev/null || echo 0)
      t=$(awk '{print $14 + $15}' "/proc/$pid/stat" 2>/dev/null || echo 0)
      rss=$((rss + ${r:-0}))
      ticks=$((ticks + ${t:-0}))
    done
    read -r _ user nice system idle iowait irq softirq steal _ </proc/stat
    total=$((user + nice + system + idle + iowait + irq + softirq + steal))
    avail=$(awk '/^MemAvailable/ {print $2}' /proc/meminfo)
    printf '{"t":%s,"rss_kb":%s,"proc_ticks":%s,"hz":%s,"host_total":%s,"host_idle":%s,"host_steal":%s,"mem_available_kb":%s}\n' \
      "$(date +%s.%N)" "$rss" "$ticks" "$(getconf CLK_TCK)" "$total" "$idle" "$steal" "$avail"
    ;;
  stop) stop_all ;;
  *) sed -n '2,13p' "$0"; exit 2 ;;
esac
