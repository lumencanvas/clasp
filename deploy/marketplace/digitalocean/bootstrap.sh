#!/bin/bash
set -euo pipefail

# CLASP Relay bootstrap -- run on a fresh Ubuntu 22.04 droplet
# Usage: curl -fsSL https://raw.githubusercontent.com/lumencanvas/clasp/v5.0.0/deploy/marketplace/digitalocean/bootstrap.sh | bash
#
# Files come from the same release tag (CLASP_REF), never from a branch.

CLASP_REF="${CLASP_REF:-v5.0.0}"
REPO="https://raw.githubusercontent.com/lumencanvas/clasp/${CLASP_REF}/deploy/marketplace/digitalocean"

echo "==> Installing Docker"
apt-get update -qq
apt-get install -y -qq ca-certificates curl gnupg
install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/ubuntu/gpg | gpg --dearmor -o /etc/apt/keyrings/docker.gpg
chmod a+r /etc/apt/keyrings/docker.gpg
echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] https://download.docker.com/linux/ubuntu $(. /etc/os-release && echo "$VERSION_CODENAME") stable" > /etc/apt/sources.list.d/docker.list
apt-get update -qq
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq docker-ce docker-ce-cli containerd.io docker-compose-plugin
systemctl enable docker

echo "==> Pulling CLASP images"
docker pull ghcr.io/lumencanvas/clasp-relay:5.0.0
docker pull caddy:2.11.9-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0

echo "==> Installing clasp-setup"
mkdir -p /opt/clasp /var/lib/clasp
curl -fsSL "$REPO/files/clasp-setup" -o /usr/local/bin/clasp-setup
chmod +x /usr/local/bin/clasp-setup
curl -fsSL "$REPO/files/docker-compose.yml.tpl" -o /opt/clasp/docker-compose.yml.tpl
curl -fsSL "$REPO/files/Caddyfile.tpl" -o /opt/clasp/Caddyfile.tpl

echo "==> Installing MOTD"
mkdir -p /var/lib/digitalocean
curl -fsSL "$REPO/files/application.info" -o /var/lib/digitalocean/application.info
curl -fsSL "$REPO/files/99-one-click" -o /etc/update-motd.d/99-one-click
chmod +x /etc/update-motd.d/99-one-click
chmod -x /etc/update-motd.d/10-help-text 2>/dev/null || true
chmod -x /etc/update-motd.d/50-motd-news 2>/dev/null || true

echo "==> Applying host network tuning (sysctl)"
# See deploy/relay/README.md (Scaling and production tuning). The container
# raises its file-descriptor limit via docker-compose; these host sysctls cover
# the listen backlog, socket buffer caps and connection tracking table, which a
# container cannot set for itself. Same settings as scripts/04-sysctl.sh.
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
# entries; a client through Caddy takes two, so new connections were dropped
# at about 4000 clients. 131072 entries cost at most about 40 MB.
net.netfilter.nf_conntrack_max = 131072
EOF
# The setting applies only once the module is loaded: load it now, and at
# boot before systemd-sysctl runs, with a hash table to match.
echo nf_conntrack > /etc/modules-load.d/clasp-conntrack.conf
echo "options nf_conntrack hashsize=32768" > /etc/modprobe.d/clasp-conntrack.conf
modprobe nf_conntrack
sysctl --system >/dev/null

echo "==> Configuring firewall"
ufw default deny incoming
ufw default allow outgoing
ufw allow 22/tcp
ufw allow 80/tcp
ufw allow 443/tcp
ufw allow 443/udp
ufw allow 1883/tcp
ufw allow 8000/udp
ufw --force enable

echo ""
echo "  Done. Run 'clasp-setup' to configure your relay."
echo ""
