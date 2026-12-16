#!/usr/bin/env bash
# What a result depends on besides the code: machine, kernel and limits.
# One JSON object on standard output.
set -uo pipefail
read_or() { cat "$1" 2>/dev/null || echo "$2"; }
python3 - <<PY
import json, os, platform, subprocess
def sh(cmd):
    try: return subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.strip()
    except Exception: return ""
cpu = sh("grep -m1 'model name' /proc/cpuinfo | cut -d: -f2").strip()
mem_kb = int(sh("awk '/MemTotal/ {print \$2}' /proc/meminfo") or 0)
print(json.dumps({
  "hostname": platform.node(),
  "kernel": platform.release(),
  "os": sh(". /etc/os-release && echo \$PRETTY_NAME"),
  "cpu": cpu, "vcpus": os.cpu_count(), "mem_mb": mem_kb // 1024,
  "sysctl": {k: sh(f"sysctl -n {k}") for k in [
      "net.core.somaxconn", "net.ipv4.tcp_max_syn_backlog", "net.ipv4.tcp_mem",
      "net.ipv4.tcp_rmem", "net.ipv4.tcp_wmem", "net.core.rmem_max", "net.core.wmem_max",
      "net.ipv4.ip_local_port_range", "fs.file-max", "fs.nr_open",
      "net.netfilter.nf_conntrack_max"]},
  "nofile_root": sh("ulimit -n"),
  "relay_nofile": sh("cat /proc/\$(pgrep -x clasp-relay | head -1)/limits 2>/dev/null | awk '/open files/ {print \$4}'"),
  "clock": sh("timedatectl show -p NTPSynchronized --value"),
  "docker": sh("docker --version 2>/dev/null"),
}, indent=1))
PY
