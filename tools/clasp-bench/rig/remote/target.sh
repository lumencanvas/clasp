#!/usr/bin/env bash
# On the target droplet: run the relay the way a run asks, fresh each time.
#
#   target.sh setup                 marketplace sysctls, relay from /root/bin
#   target.sh start MODE [ARGS...]  stop whatever runs, start the relay:
#     native   the binary as a systemd service, plain WS on 7330
#     docker   the same binary in a container (ubuntu:24.04), 7330 published
#     caddy    that container behind Caddy, WSS on 443 (tls internal), laid
#              out as the marketplace image's docker-compose file
#   target.sh stop
#   target.sh perf SECONDS OUT      profile the relay (perf, call graphs)
#
# Logging is as in the marketplace image (RUST_LOG=info, LOG_FORMAT=json)
# unless RUST_LOG is set.
set -euo pipefail
BIN=/root/bin/clasp-relay
COMMON=(--host 0.0.0.0 --ws-port 7330 --max-sessions 0 --name bench
  --health-port 7360 --health-host 0.0.0.0)
CADDY_IMAGE='caddy:2.11.9-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0'

# Wait for a boot-time apt run to let go of the package locks.
apt_wait() {
  for _ in $(seq 150); do
    fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 || return 0
    sleep 2
  done
}

wait_up() {
  for _ in $(seq 100); do
    if curl -fsS -o /dev/null "http://127.0.0.1:7360/healthz" 2>/dev/null; then return 0; fi
    sleep 0.1
  done
  echo "target: relay did not come up" >&2
  return 1
}

need_docker() {
  command -v docker >/dev/null && return 0
  apt_wait
  DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 install -y -q docker.io >/dev/null
  systemctl enable --now docker >/dev/null
  docker network create clasp >/dev/null
}

stop_all() {
  systemctl stop clasp-relay 2>/dev/null || true
  systemctl reset-failed clasp-relay 2>/dev/null || true
  if command -v docker >/dev/null; then
    docker rm -f relay caddy >/dev/null 2>&1 || true
  fi
  pkill -x clasp-relay 2>/dev/null || true
  sleep 0.5
}

case "$1" in
  setup)
    # The marketplace image's host tuning (deploy/marketplace/digitalocean/
    # scripts/04-sysctl.sh), over the bench defaults.
    cat >/etc/sysctl.d/99-clasp.conf <<'SYS'
net.core.somaxconn = 4096
net.core.rmem_max = 262144
net.core.wmem_max = 262144
SYS
    sysctl --system >/dev/null
    apt_wait
    DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 update -q >/dev/null
    ;;
  start)
    mode=$2
    shift 2
    stop_all
    case "$mode" in
      native)
        systemd-run --unit clasp-relay --property LimitNOFILE=1048576 \
          --setenv RUST_LOG="${RUST_LOG:-info}" --setenv LOG_FORMAT=json \
          "$BIN" "${COMMON[@]}" "$@" >/dev/null
        ;;
      docker | caddy)
        need_docker
        publish=(-p 7330:7330)
        [ "$mode" = caddy ] && publish=()
        docker run -d --name relay --network clasp --ulimit nofile=1048576:1048576 \
          -e RUST_LOG="${RUST_LOG:-info}" -e LOG_FORMAT=json -v "$BIN:/usr/local/bin/clasp-relay:ro" \
          -v /root/cfg:/root/cfg:ro -p 7360:7360 -p 7350:7350 "${publish[@]}" \
          ubuntu:24.04 clasp-relay "${COMMON[@]}" "$@" >/dev/null
        if [ "$mode" = caddy ]; then
          mkdir -p /root/caddy
          cat >/root/caddy/Caddyfile <<'CADDY'
{
	default_sni bench.test
	auto_https disable_redirects
}
bench.test {
	tls internal
	handle /auth/* {
		reverse_proxy relay:7350
	}
	handle {
		reverse_proxy relay:7330 {
			health_uri /healthz
			health_port 7360
			health_interval 10s
		}
	}
}
CADDY
          docker run -d --name caddy --network clasp -p 443:443 \
            -v /root/caddy/Caddyfile:/etc/caddy/Caddyfile:ro "$CADDY_IMAGE" >/dev/null
          # Up once it answers over TLS (any HTTP status).
          for _ in $(seq 100); do
            code=$(curl -sk -o /dev/null -w '%{http_code}' --resolve bench.test:443:127.0.0.1 \
              https://bench.test/ 2>/dev/null || true)
            [ "${code:-000}" != 000 ] && break
            sleep 0.2
          done
        fi
        ;;
      *) echo "target: unknown mode $mode" >&2; exit 2 ;;
    esac
    wait_up
    ;;
  stop) stop_all ;;
  perf)
    secs=$2
    out=$3
    command -v perf >/dev/null || DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 install -y -q \
      linux-tools-common "linux-tools-$(uname -r)" >/dev/null
    pid=$(pgrep -x clasp-relay | head -1)
    perf record -F 199 -g -p "$pid" -o /root/perf.data -- sleep "$secs" >/dev/null 2>&1
    perf report -i /root/perf.data --no-children --percent-limit 0.5 --stdio 2>/dev/null | head -400 >"$out"
    perf script -i /root/perf.data 2>/dev/null | gzip >"$out.script.gz"
    rm -f /root/perf.data
    ;;
  *) sed -n '2,15p' "$0"; exit 2 ;;
esac
