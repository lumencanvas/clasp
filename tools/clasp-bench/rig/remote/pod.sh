#!/usr/bin/env bash
# On a pod droplet: one relay of the cluster, and the faults C6 puts it
# through. /root/pod.env holds NATS_URL, NATS_USER, NATS_PASSWORD,
# REDIS_URL and EXTRA (more relay flags).
#
#   pod.sh start NAME            the relay as a systemd service
#   pod.sh kill | term           SIGKILL, or SIGTERM (drains, as an upgrade)
#   pod.sh cut SECS              drop its NATS traffic (4222) for SECS
#   pod.sh slow SECS PERCENT     cap the relay at PERCENT of a CPU for SECS
#   pod.sh skew SECS OFFSET      move the clock OFFSET seconds for SECS
set -euo pipefail
case "$1" in
  start)
    name=$2
    systemctl stop clasp-relay 2>/dev/null || true
    systemctl reset-failed clasp-relay 2>/dev/null || true
    # shellcheck disable=SC1091
    . /root/pod.env
    # shellcheck disable=SC2086
    systemd-run --unit clasp-relay --property LimitNOFILE=1048576 \
      --setenv RUST_LOG=info --setenv LOG_FORMAT=json \
      --setenv NATS_URL="$NATS_URL" --setenv NATS_USER="$NATS_USER" \
      --setenv NATS_PASSWORD="$NATS_PASSWORD" --setenv REDIS_URL="$REDIS_URL" \
      /root/bin/clasp-relay --host 0.0.0.0 --ws-port 7330 --max-sessions 0 \
      --name "$name" --pod-id "$name" --health-port 7360 --health-host 0.0.0.0 \
      --drain-timeout 10 $EXTRA >/dev/null
    for _ in $(seq 600); do
      curl -fsS -o /dev/null http://127.0.0.1:7360/readyz 2>/dev/null && exit 0
      sleep 0.1
    done
    echo "pod: $name not ready after 60 s" >&2
    exit 1
    ;;
  # systemctl kill fails when it cannot signal helper processes, after
  # killing the relay; signal the relay alone.
  kill) pkill -KILL -x clasp-relay || true ;;
  term) systemctl stop clasp-relay ;;
  cut)
    iptables -I OUTPUT -p tcp --dport 4222 -j DROP
    iptables -I INPUT -p tcp --sport 4222 -j DROP
    sleep "$2"
    iptables -D OUTPUT -p tcp --dport 4222 -j DROP
    iptables -D INPUT -p tcp --sport 4222 -j DROP
    ;;
  slow)
    systemctl set-property --runtime clasp-relay "CPUQuota=$3%"
    sleep "$2"
    systemctl set-property --runtime clasp-relay CPUQuota=
    ;;
  skew)
    timedatectl set-ntp false
    date -s "@$(($(date +%s) + $3))" >/dev/null
    sleep "$2"
    date -s "@$(($(date +%s) - $3))" >/dev/null
    timedatectl set-ntp true
    ;;
  *) sed -n '2,12p' "$0"; exit 2 ;;
esac
