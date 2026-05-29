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
EOF

sysctl --system >/dev/null
echo "    Host network tuning applied."
