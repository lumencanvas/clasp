#!/bin/bash
set -euo pipefail

echo "==> Applying host network tuning (sysctl)"

# See deploy/relay/README.md (Scaling and production tuning). The container
# already raises its file-descriptor limit via docker-compose; these host
# sysctls cover the listen backlog and socket buffer caps that a container
# cannot set for itself.
cat > /etc/sysctl.d/99-clasp.conf <<'EOF'
# CLASP relay host network tuning
# See deploy/relay/README.md (Scaling and production tuning).

# Listen backlog: meet or exceed the accept burst during connection storms.
net.core.somaxconn = 4096

# Socket buffer caps. Per-socket buffers dominate memory at scale, so these are
# sized for many small-message connections, trading buffer size for connection
# count. Raise only if the relay carries large payloads.
net.core.rmem_max = 262144
net.core.wmem_max = 262144

# Connection tracking. Docker's port publishing and the firewall track every
# connection, and on a 1 GB droplet the kernel sizes the table at 8192
# entries; a client through Caddy takes two (published port, then Caddy to
# the relay), so new connections were dropped at about 4000 clients.
# 131072 entries cost at most about 40 MB, and only when that many are in use.
net.netfilter.nf_conntrack_max = 131072
EOF

# The table's settings apply only once the module is loaded, so load it at
# boot before systemd-sysctl runs, with a hash table to match.
echo nf_conntrack > /etc/modules-load.d/clasp-conntrack.conf
echo "options nf_conntrack hashsize=32768" > /etc/modprobe.d/clasp-conntrack.conf
modprobe nf_conntrack

sysctl --system >/dev/null
echo "    Host network tuning applied."
