# CLASP Relay Stress Test Report

**Target:** `wss://relay.clasp.to` (DigitalOcean deployment)
**Date:** 2026-01-25
**Test Suite:** `relay-stress-tests` (release build)

This report is about the 4.x relay that served `relay.clasp.to` on that date. It has not been repeated against 5.0; what 5.0 changed for each issue is in [Status in 5.0](#status-in-50), and 5.0 load measurements are in [`tools/clasp-bench/results/`](../tools/clasp-bench/results/).

## Executive Summary

The stress testing revealed **critical issues** with the production relay:

1. **Server crashed/became unresponsive** after ~2 minutes of sustained load testing
2. **Subscription pattern bug**: globstar `/**` patterns fail to match
3. **Payload size limit**: 64KB+ payloads silently fail
4. **Connection resets**: frequent under load without graceful handling

---

## Test Results Before Server Became Unresponsive

### Latency Benchmarks

| Metric | SET→ACK | PUB→SUB |
|--------|---------|---------|
| Min | 91.26ms | 97.98ms |
| **p50** | **96.06ms** | **103.68ms** |
| p95 | 117.18ms | 113.28ms |
| **p99** | **129.22ms** | **115.65ms** |
| Max | 131.84ms | 116.16ms |
| Mean | 98.82ms | 104.37ms |

**Assessment:** Latencies are reasonable for a WAN relay but higher than local (~100ms RTT).

### Throughput Benchmarks

| Test | Result |
|------|--------|
| Single client | 407 msg/s, 100% ACK |
| Fanout (10 subs × 100 msgs) | 1000/1000 delivered (100%) |

**Assessment:** Good throughput with perfect delivery in controlled tests.

### Concurrency Stress

| Test | Result |
|------|--------|
| 100 concurrent clients | 100/100 success (100%) |
| 10 writers × 100 writes to same address | 1000/1000 ACKs |
| 50 rapid connect/disconnect cycles | 50/50 success |

**Assessment:** Excellent concurrency handling.

### Protocol Correctness

| Test | Result |
|------|--------|
| Subscription patterns | **FAILED**: `/**` globstar broken |
| Message ordering | PASSED: 0 out-of-order |
| State consistency | PASSED: late joiner correct |
| Bundle atomicity | PASSED: 3/3 delivered |

### Edge Cases

| Test | Result |
|------|--------|
| 1KB payload | OK (117ms) |
| 4KB payload | OK (102ms) |
| 16KB payload | OK (108ms) |
| 64KB payload | **SEND FAILED** |
| 256KB payload | **SEND FAILED** |
| Special characters | All OK (dashes, underscores, unicode) |
| Null/empty values | All 7 types OK |

### Sustained Load

| Metric | Value |
|--------|-------|
| Duration | 30 seconds |
| Messages sent | 8,243 |
| Throughput | 275 msg/s |
| Delivery rate | 99.6% |

**Assessment:** Good sustained throughput with near-perfect delivery.

---

## Critical Issues Found

### 1. SERVER CRASH/UNRESPONSIVENESS (CRITICAL)

After running the stress test suite (~2 minutes of testing), the server became completely unresponsive:
- WebSocket connections time out
- No graceful degradation
- No rate limiting feedback
- Server appears to have crashed or entered a bad state

**Impact:** Production outage risk under load.

**Recommendation:**
- Implement connection rate limiting with backpressure
- Add circuit breakers
- Monitor and auto-restart on failure
- Consider horizontal scaling

### 2. SUBSCRIPTION GLOBSTAR BUG (HIGH)

The `/**` globstar pattern does not match addresses correctly:

```
Pattern: /stress-test/.../patterns/**
Address: /stress-test/.../patterns/a
Expected: MATCH
Actual: NO MATCH
```

**Impact:** Core subscription functionality broken.

**Location:** Likely in `clasp-router/src/subscription.rs` pattern matching logic.

### 3. PAYLOAD SIZE LIMIT (MEDIUM)

Messages with payloads >16KB fail silently:
- 16KB: Works
- 64KB: SEND FAILED
- 256KB: SEND FAILED

**Impact:** Large data (images, audio, config files) cannot be transmitted.

**Recommendation:**
- Document the limit explicitly
- Return proper error instead of silent failure
- Consider chunking support

### 4. CONNECTION RESETS UNDER LOAD (MEDIUM)

Frequent errors:
```
WebSocket protocol error: Connection reset without closing handshake
```

**Impact:** Clients experience unexpected disconnections.

**Recommendation:**
- Implement graceful shutdown
- Add connection draining
- Improve WebSocket close handling

---

## Test Files Created

1. `clasp-e2e/src/bin/public_relay_tests.rs`: Basic functionality tests
2. `clasp-e2e/src/bin/relay_stress_tests.rs`: Stress tests

**Run commands:**
```bash
# Basic tests
cargo run -p clasp-e2e --bin public-relay-tests

# Stress tests (release build recommended)
cargo run -p clasp-e2e --bin relay-stress-tests --release

# With P2P
cargo run -p clasp-e2e --bin relay-stress-tests --release --features p2p
```

---

## Status in 5.0

What the 5.0 relay has for each issue and recommendation above. None of it was measured by this report.

| Issue or recommendation | In 5.0 |
|---|---|
| Globstar `/**` matching | A trailing `**` matches one or more segments, and matching is the same in the router, snapshots, scopes and every client |
| Rate limiting and backpressure | A token bucket per client (`--rate-limit`, `--rate-burst`); outbound queues bounded in messages and bytes (`--max-queued-messages`, `--max-queued-bytes`), past which best-effort messages are dropped and the client gets ERROR 503 |
| Handshakes under load | WebSocket and QUIC handshakes run in their own tasks with timeouts and a cap on pending handshakes |
| Health monitoring | `/healthz` and `/readyz` (`--health-port`) and Prometheus metrics (`--metrics-port`); restarting is left to the supervisor (the compose files use `restart: unless-stopped`) |
| Payload size | A message holds at most 65,535 bytes ([Limits](../docs/concepts/limits.md)); the codec refuses a larger frame with a `payload too large` error. There is no chunking |
| Graceful shutdown and draining | On SIGTERM or SIGINT the relay stops accepting and closes every session, waiting up to `--drain-timeout` seconds |
| Horizontal scaling | Several relays on a NATS bus (`--nats-url`); see the [cluster guide](../docs/deployment/cluster.md) |
| Circuit breakers, connection pooling, CDN or edge distribution | Not built; federation (`--federation-hub`) joins relays at different sites |

## Conclusion

On 2026-01-25 the relay had good baseline functionality but **was not production-ready** for high-load scenarios: the server crashed under stress testing, and there was a critical subscription pattern bug. For the 5.0 relay, see [Status in 5.0](#status-in-50).
