# CLASP images built from this repository.
#
#   docker build -t clasp-relay .               # the relay (default target)
#   docker build -t clasp-cli --target cli .    # the clasp CLI, for clasp bridge
#
# Unlike deploy/relay/Dockerfile, which builds the relay from the crates
# published on crates.io, this builds from the source in this checkout, so the
# image carries unreleased crates (the cluster backends included).
#
# Run:
#   docker run -p 7330:7330 clasp-relay
#   docker run --rm clasp-cli bridge -b osc -a 0.0.0.0:9000 -r ws://relay:7330

# 1.95: the BACnet bridge's crates (bacnet-client 0.16, in the CLI and the
# relay's bridges) need it; rusqlite 0.44 needs 1.89.
FROM rust:1.95-slim-bookworm AS base
RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config libssl-dev libasound2-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
# Use the image's toolchain, not the one rust-toolchain.toml would download.
RUN rm -f rust-toolchain.toml

FROM base AS relay-build
WORKDIR /src/deploy/relay
RUN cargo build --release --locked --features full

FROM base AS cli-build
RUN cargo build --release -p clasp-cli

FROM debian:bookworm-slim AS cli
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates libssl3 libasound2 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -s /bin/false clasp
COPY --from=cli-build /src/target/release/clasp /usr/local/bin/clasp
USER clasp
ENTRYPOINT ["clasp"]
CMD ["--help"]

FROM debian:bookworm-slim AS relay
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r -g 999 clasp && useradd -r -u 999 -g clasp -s /bin/false clasp \
    && mkdir -p /data && chown clasp:clasp /data
COPY --from=relay-build /src/deploy/relay/target/release/clasp-relay /usr/local/bin/clasp-relay
COPY deploy/relay/config /etc/clasp/
WORKDIR /data
USER clasp
# WebSocket, rendezvous, MQTT, OSC (UDP), health
EXPOSE 7330 7340 1883 8000/udp 7360
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -sf http://localhost:7360/healthz || exit 1
ENTRYPOINT ["clasp-relay"]
# The chat config in /etc/clasp is named, not found: finding it is deprecated.
CMD ["--ws-port", "7330", "--health-port", "7360", "--app-config", "/etc/clasp/chat.json"]
