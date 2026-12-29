# CLASP Relay Server Dockerfile
#
# This is a STANDALONE deployment that uses published crates from crates.io.
# No monorepo dependencies required.
#
# Build:
#   docker build -t clasp-relay .
#
# Run:
#   docker run -p 7330:7330 clasp-relay

# 1.95: the BACnet bridge's crates (bacnet-client 0.16), in the bridges
# feature in full, need it; rusqlite 0.44 needs 1.89.
FROM rust:1.95-slim-bookworm AS builder

# Install build dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

# Copy only the relay source (standalone)
COPY Cargo.toml Cargo.lock* ./
COPY src ./src

# Strip [patch.crates-io] section (only used for local dev, not Docker builds)
RUN sed -i '/^\[patch\.crates-io\]/,$d' Cargo.toml

# Build the relay binary with all protocol support. Not --locked: the
# committed Cargo.lock resolves the clasp crates through the path patch
# stripped above. The root Dockerfile builds from the checkout, locked.
RUN cargo build --release --features full

# Runtime image
FROM debian:bookworm-slim

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    curl \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

# Copy binary from builder
COPY --from=builder /app/target/release/clasp-relay /usr/local/bin/clasp-relay

# Copy app config files
COPY config /etc/clasp/

# Create non-root user and data directory. The uid and gid are fixed (999):
# a host directory mounted at /data must be owned by them (clasp-setup
# and deploy/droplet/setup.sh chown it).
RUN groupadd -r -g 999 clasp && useradd -r -u 999 -g clasp -s /bin/false clasp && \
    mkdir -p /data && chown clasp:clasp /data
WORKDIR /data
USER clasp

# WebSocket port
EXPOSE 7330
# Rendezvous API port
EXPOSE 7340
# MQTT port
EXPOSE 1883
# OSC port (UDP)
EXPOSE 8000/udp

# Health check
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -sf http://localhost:7360/healthz || exit 1

ENTRYPOINT ["clasp-relay"]
# The chat config in /etc/clasp is named, not found: finding it is deprecated.
CMD ["--ws-port", "7330", "--health-port", "7360", "--name", "relay.clasp.chat", "--app-config", "/etc/clasp/chat.json"]
