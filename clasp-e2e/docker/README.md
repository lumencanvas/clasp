# CLASP Docker Test Infrastructure

Docker configurations for the CLASP integration tests.

## Quick Start

```bash
# Brokers for the integration tests (Mosquitto, Redis, Toxiproxy, an OSC echo server)
docker-compose up -d
cargo run -p clasp-e2e --bin broker-tests
docker-compose down

# Build the load test images
docker-compose -f docker-compose.load-test.yml build

# Run load tests
docker-compose -f docker-compose.load-test.yml up

# Run chaos tests
docker-compose -f docker-compose.chaos-test.yml up
```

`broker-tests` finds the broker at `CLASP_MQTT_HOST` (default `localhost:1883`).

## Available Images

### Router (`router.dockerfile`)
Minimal CLASP router image for testing.

```bash
docker build -f router.dockerfile -t clasp-router ../..
docker run -p 7330:7330 clasp-router
```

### Load Generator (`load-generator.dockerfile`)
Holds the `load-tests`, `sustained-load-benchmarks` and `soak-tests` binaries and runs `load-tests` by default.

```bash
docker build -f load-generator.dockerfile -t clasp-load-generator ../..
docker run clasp-load-generator
```

`load-tests` measures the codec in process and does not connect to a router. The image sets `ROUTER_URL`, `NUM_CLIENTS`, `MESSAGES_PER_CLIENT` and `DURATION_SECS`, but none of its binaries reads them.

### Network Simulator (`network-sim.dockerfile`)
Network impairment testing with Linux tc/netem. Holds `network-simulation-tests`, `chaos-tests` and `simulate-network.sh`; its entrypoint is `/bin/bash`.

```bash
docker build -f network-sim.dockerfile -t clasp-network-sim ../..
docker run --cap-add=NET_ADMIN clasp-network-sim \
  /usr/local/bin/simulate-network.sh 100 20 5
```

Network simulation parameters:
- First arg: Latency in milliseconds
- Second arg: Jitter in milliseconds
- Third arg: Packet loss percentage

The script impairs `eth0` (or `$INTERFACE`). `network-simulation-tests` and `chaos-tests` start their own router in the same process and talk to it over the loopback, so an impairment of `eth0` does not reach them; impair `lo` for that, as below.

## Compose Configurations

### Load Test (`docker-compose.load-test.yml`)
A router container and the load generator. The load generator runs `load-tests`, which does not use the router.

```bash
docker-compose -f docker-compose.load-test.yml up
```

### Chaos Test (`docker-compose.chaos-test.yml`)
A router container, `chaos-tests`, and `network-simulation-tests` after `simulate-network.sh 50 10 1`.

```bash
docker-compose -f docker-compose.chaos-test.yml up
```

### Known problems

- `router.dockerfile` builds `-p clasp-router`, the library crate, so there is no `clasp-router` binary to copy and the image does not build. The binary comes from `-p clasp-router-server` (`tools/clasp-router`), and it takes `--listen`, not the image's `--bind`.
- The `chaos-runner` service's command is passed to the image's `/bin/bash` entrypoint, which cannot run a binary as a script.

## Manual Server Testing

For testing on a dedicated server:

```bash
# 1. Start router
cargo build --release -p clasp-router-server -p clasp-bench
./target/release/clasp-router --listen 0.0.0.0:7330 &

# 2. Load it from another machine (see tools/clasp-bench)
./target/release/clasp-bench run tools/clasp-bench/scenarios/fanout.json \
  --set url=ws://your-server:7330

# 3. Monitor resources
htop  # CPU/memory
ss -s  # Socket stats
```

## Network Simulation on Linux (without Docker)

Requires root access:

```bash
# Add 50ms latency with 10ms jitter and 1% loss
sudo tc qdisc add dev lo root netem delay 50ms 10ms loss 1%

# Run tests
cargo run -p clasp-e2e --bin network-simulation-tests

# Remove impairment
sudo tc qdisc del dev lo root
```

## Network Simulation on macOS (without Docker)

Requires sudo:

```bash
# Enable packet filter
sudo pfctl -e

# Create dummynet pipe with 50ms delay
sudo dnctl pipe 1 config delay 50ms
echo "dummynet in on lo0 pipe 1" | sudo pfctl -f -

# Run tests
cargo run -p clasp-e2e --bin network-simulation-tests

# Disable
sudo pfctl -d
```
