#!/usr/bin/env bash
# Runs on the droplet: start the given relay image, and go back to the one
# before it if the new one is not healthy.
#
#   deploy.sh ghcr.io/lumencanvas/clasp-relay@sha256:...
set -euo pipefail
cd "$(dirname "$0")"

image="$1"
touch .env
previous="$(sed -n 's/^RELAY_IMAGE=//p' .env)"

use_image() {
  sed -i '/^RELAY_IMAGE=/d' .env
  echo "RELAY_IMAGE=$1" >> .env
}

use_image "$image"
if docker compose pull -q && docker compose up -d --wait --wait-timeout 90; then
  docker compose exec -T caddy caddy reload --config /etc/caddy/Caddyfile
  # Older images only: one day back is kept for a quick return.
  docker image prune -af --filter "until=24h" >/dev/null
  echo "Running $image"
  exit 0
fi

echo "The new relay is not healthy:" >&2
docker compose logs --tail 40 relay >&2 || true
if [ -n "$previous" ]; then
  echo "Going back to $previous" >&2
  use_image "$previous"
  docker compose up -d --wait --wait-timeout 90
fi
exit 1
