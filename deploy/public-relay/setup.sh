#!/usr/bin/env bash
# First boot of the public relay's droplet (Ubuntu 24.04). Pass it as user
# data, or run it as root. See README.md.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

apt-get update
apt-get install -y docker.io docker-compose-v2 git

# Host limits, from docs/deployment/scaling.md.
echo nf_conntrack > /etc/modules-load.d/clasp-conntrack.conf
modprobe nf_conntrack
cat > /etc/sysctl.d/99-clasp.conf <<'CONF'
net.core.somaxconn = 4096
net.core.rmem_max = 262144
net.core.wmem_max = 262144
net.netfilter.nf_conntrack_max = 131072
CONF
sysctl --system >/dev/null

if [ ! -f /swapfile ]; then
  fallocate -l 2G /swapfile
  chmod 600 /swapfile
  mkswap /swapfile >/dev/null
  swapon /swapfile
  echo "/swapfile none swap sw 0 0" >> /etc/fstab
fi

cat > /etc/docker/daemon.json <<'CONF'
{ "log-driver": "json-file", "log-opts": { "max-size": "20m", "max-file": "3" } }
CONF
systemctl enable docker
systemctl restart docker

[ -d /opt/clasp/.git ] || git clone --filter=blob:none https://github.com/lumencanvas/clasp.git /opt/clasp

# The only command the deploy key may run: "<commit on main> <image digest>".
cat > /usr/local/bin/clasp-deploy <<'CONF'
#!/usr/bin/env bash
set -euo pipefail
read -r commit image extra <<< "${SSH_ORIGINAL_COMMAND:-$*}"
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo "Not a commit" >&2; exit 2; }
[[ "$image" =~ ^ghcr\.io/lumencanvas/clasp-relay@sha256:[0-9a-f]{64}$ ]] || { echo "Not a relay image" >&2; exit 2; }
[ -z "${extra:-}" ] || { echo "Too many arguments" >&2; exit 2; }
exec 9> /run/clasp-deploy.lock
flock 9
cd /opt/clasp
git fetch -q origin main
git merge-base --is-ancestor "$commit" origin/main || { echo "Not on main" >&2; exit 2; }
git checkout -qf --detach "$commit"
exec deploy/public-relay/deploy.sh "$image"
CONF
chmod 755 /usr/local/bin/clasp-deploy
touch /root/.clasp-setup-done
