#!/usr/bin/env bash
# On a load droplet: build the relay (features full, as the Docker image
# is built) and clasp-bench from /root/src.tar.gz into /root/bin.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
# Wait for a boot-time apt run to let go of the package locks.
apt_wait() {
  for _ in $(seq 150); do
    fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1 || return 0
    sleep 2
  done
}
apt_wait
apt-get -o DPkg::Lock::Timeout=300 update -q >/dev/null
apt-get -o DPkg::Lock::Timeout=300 install -y -q build-essential pkg-config libssl-dev cmake >/dev/null
if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
fi
# shellcheck disable=SC1091
. "$HOME/.cargo/env"
rm -rf /root/clasp
mkdir -p /root/clasp /root/bin
tar -C /root/clasp -xzf /root/src.tar.gz
export CARGO_INCREMENTAL=0
(cd /root/clasp && cargo build -q --release --locked -p clasp-bench)
(cd /root/clasp/deploy/relay && cargo build -q --release --locked --features full)
cp /root/clasp/target/release/clasp-bench /root/clasp/deploy/relay/target/release/clasp-relay /root/bin/
/root/bin/clasp-relay --version
cat /root/clasp/COMMIT
