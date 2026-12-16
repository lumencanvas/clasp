#!/usr/bin/env bash
# On a NATS droplet: one server of a three-server JetStream cluster, in the
# official nats image, with the account and permissions of
# deploy/relay/config/nats-cluster.conf (copied to /root/nats-cluster.conf).
#
#   nats.sh setup NAME PEER_IP...   (CLASP_NATS_PASSWORD in the environment)
#   nats.sh start | stop | kill
#   nats.sh isolate PEER_IP...      drop cluster traffic (6222) with those peers
#   nats.sh heal
set -euo pipefail
IMAGE=nats:2.11
apt_wait() {
  for _ in $(seq 150); do
    fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 || return 0
    sleep 2
  done
}
case "$1" in
  setup)
    name=$2
    shift 2
    if ! command -v docker >/dev/null; then
      apt_wait
      DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 install -y -q docker.io >/dev/null
      systemctl enable --now docker >/dev/null
    fi
    mkdir -p /data /root/nats
    routes=$(for p in "$@"; do printf 'nats-route://%s:6222, ' "$p"; done)
    {
      cat /root/nats-cluster.conf
      printf '\nserver_name: %s\ncluster {\n  name: clasp\n  listen: 0.0.0.0:6222\n  routes: [ %s ]\n}\n' \
        "$name" "${routes%, }"
    } >/root/nats/nats.conf
    printf 'CLASP_NATS_PASSWORD=%s\n' "$CLASP_NATS_PASSWORD" >/root/nats/env
    chmod 600 /root/nats/env
    docker pull -q "$IMAGE" >/dev/null
    ;;
  start)
    docker rm -f nats >/dev/null 2>&1 || true
    docker run -d --name nats --network host --env-file /root/nats/env \
      -v /root/nats/nats.conf:/nats.conf:ro -v /data:/data "$IMAGE" -c /nats.conf >/dev/null
    ;;
  stop) docker stop nats >/dev/null ;;
  kill) docker kill nats >/dev/null ;;
  isolate)
    shift
    for p in "$@"; do
      iptables -I INPUT -s "$p" -p tcp --dport 6222 -j DROP
      iptables -I INPUT -s "$p" -p tcp --sport 6222 -j DROP
      iptables -I OUTPUT -d "$p" -p tcp --dport 6222 -j DROP
      iptables -I OUTPUT -d "$p" -p tcp --sport 6222 -j DROP
    done
    ;;
  heal) iptables -F INPUT && iptables -F OUTPUT ;;
  *) sed -n '2,10p' "$0"; exit 2 ;;
esac
