#!/usr/bin/env bash
# Sample the target every INTERVAL seconds until killed, one JSON line each:
# resident memory and CPU of the relay, clasp-bench, Caddy and Docker's processes, the
# machine's CPU split (steal: time the hypervisor gave to others), kernel
# TCP memory and sockets, and conntrack use.
#   monitor.sh OUT [INTERVAL]
set -uo pipefail
out=$1
every=${2:-1}
hz=$(getconf CLK_TCK)
proc_stats() {  # name pattern -> "rss_kb cpu_ticks" summed over matches
  local rss=0 ticks=0 pid
  for pid in $(pgrep -x "$1" 2>/dev/null); do
    local r t
    r=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status" 2>/dev/null || echo 0)
    t=$(awk '{print $14 + $15}' "/proc/$pid/stat" 2>/dev/null || echo 0)
    rss=$((rss + ${r:-0})); ticks=$((ticks + ${t:-0}))
  done
  echo "$rss $ticks"
}
while true; do
  read -r relay_rss relay_ticks < <(proc_stats clasp-relay)
  read -r bench_rss bench_ticks < <(proc_stats clasp-bench)
  read -r caddy_rss caddy_ticks < <(proc_stats caddy)
  read -r dockerd_rss _ < <(proc_stats dockerd)
  read -r containerd_rss _ < <(proc_stats containerd)
  read -r shim_rss _ < <(proc_stats containerd-shim-runc-v2)
  read -r proxy_rss proxy_ticks < <(proc_stats docker-proxy)
  read -r _ user nice system idle iowait irq softirq steal _ < /proc/stat
  tcp=$(awk '/^TCP:/ {print $3, $11}' /proc/net/sockstat)
  read -r tcp_inuse tcp_mem_pages <<<"$tcp"
  ct=$(cat /proc/sys/net/netfilter/nf_conntrack_count 2>/dev/null || echo -1)
  ctmax=$(cat /proc/sys/net/netfilter/nf_conntrack_max 2>/dev/null || echo -1)
  avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo)
  printf '{"t":%s,"hz":%s,"relay_rss_kb":%s,"relay_ticks":%s,"bench_rss_kb":%s,"bench_ticks":%s,"caddy_rss_kb":%s,"caddy_ticks":%s,"docker_rss_kb":%s,"docker_proxy_rss_kb":%s,"docker_proxy_ticks":%s,"cpu":{"user":%s,"nice":%s,"system":%s,"idle":%s,"iowait":%s,"irq":%s,"softirq":%s,"steal":%s},"tcp_inuse":%s,"tcp_mem_pages":%s,"conntrack":%s,"conntrack_max":%s,"mem_available_kb":%s}\n' \
    "$(date +%s.%N | cut -c1-14)" "$hz" "$relay_rss" "$relay_ticks" "$bench_rss" "$bench_ticks" "$caddy_rss" "$caddy_ticks" \
    "$((dockerd_rss + containerd_rss + shim_rss))" "$proxy_rss" "$proxy_ticks" \
    "$user" "$nice" "$system" "$idle" "$iowait" "$irq" "$softirq" "$steal" \
    "${tcp_inuse:-0}" "${tcp_mem_pages:-0}" "$ct" "$ctmax" "$avail" >>"$out"
  sleep "$every"
done
