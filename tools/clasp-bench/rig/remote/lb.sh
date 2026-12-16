#!/usr/bin/env bash
# On the load droplet for cluster runs: HAProxy in front of the pods (as
# docs/deployment/cluster.md lays out, ready checks on /readyz), and the
# Redis the pods keep presence in.
#
#   lb.sh setup POD_IP...   install both; HAProxy on :8080, Redis on the VPC
#   lb.sh redis-stop | redis-start
set -euo pipefail
apt_wait() {
  for _ in $(seq 150); do
    fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 || return 0
    sleep 2
  done
}
case "$1" in
  setup)
    shift
    if ! command -v haproxy >/dev/null || ! command -v redis-server >/dev/null; then
      apt_wait
      DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300 install -y -q haproxy redis-server >/dev/null
    fi
    sed -i 's/^bind .*/bind 0.0.0.0/; s/^protected-mode .*/protected-mode no/' /etc/redis/redis.conf
    systemctl restart redis-server
    {
      cat <<'CFG'
global
    maxconn 400000
defaults
    mode http
    timeout connect 5s
    timeout client 1h
    timeout server 1h
    timeout tunnel 1h
    option redispatch
    retries 3
frontend ws
    bind :8080
    default_backend pods
backend pods
    balance leastconn
    option httpchk GET /readyz
    http-check expect status 200
CFG
      i=1
      for ip in "$@"; do
        echo "    server pod-$i $ip:7330 check port 7360 inter 1s fall 2 rise 2"
        i=$((i + 1))
      done
    } >/etc/haproxy/haproxy.cfg
    mkdir -p /etc/systemd/system/haproxy.service.d
    printf '[Service]\nLimitNOFILE=1048576\n' >/etc/systemd/system/haproxy.service.d/limits.conf
    systemctl daemon-reload
    systemctl restart haproxy
    ;;
  redis-stop) systemctl stop redis-server ;;
  redis-start) systemctl start redis-server ;;
  *) sed -n '2,8p' "$0"; exit 2 ;;
esac
