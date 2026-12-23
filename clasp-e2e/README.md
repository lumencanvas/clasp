# CLASP Integration Test Suite

Integration, protocol and load tests for the CLASP implementation (crate `clasp-e2e`, not published).

## What This Tests

`run-all-tests` runs six groups in one process:

1. **OSC Integration**: Bidirectional communication with a real OSC library (rosc)
2. **MIDI Integration**: MIDI message parsing/generation, virtual port detection
3. **Art-Net Integration**: DMX over Ethernet with the artnet_protocol library
4. **CLASP-to-CLASP**: Message encoding/decoding, frames, patterns, bundles, state revisions
5. **Security Model**: Scope and constraint checks on JWTs with CLASP scope claims (`jsonwebtoken`). These model the scope rules; `security-pentest` tests a router's CPSK tokens and scopes over the wire
6. **Load Testing**: Codec throughput, latency distribution, memory stability

The crate has more test and benchmark binaries; see the list below.

## Running Tests

### Run All Tests
```bash
cargo run -p clasp-e2e --bin run-all-tests
```

### Run Individual Test Suites
```bash
# CLASP protocol tests
cargo run -p clasp-e2e --bin clasp-to-clasp

# Security tests
cargo run -p clasp-e2e --bin security-tests

# Load tests
cargo run -p clasp-e2e --bin load-tests
```

The OSC, MIDI and Art-Net groups run only as part of `run-all-tests`.

### Other Binaries

| Binary | What it runs |
|--------|--------------|
| `e2e-protocol-tests` | Multi-protocol end-to-end tests |
| `relay-e2e` | Relay server end-to-end tests |
| `public-relay-tests` | The main client features against the public relay, `wss://relay.clasp.to` |
| `relay-stress-tests` | Relay stress tests |
| `bridge-tests` | `clasp-bridge` bridges |
| `broker-tests` | MQTT broker integration |
| `network-tests`, `network-simulation-tests`, `chaos-tests` | Router behavior under simulated network conditions, crashes, disconnect storms and connection churn |
| `security-pentest` | Attacks against a router in authenticated mode |
| `soak-tests` | Long-running soak |
| `embedded-tests` | `clasp-embedded` |
| `hardware-tests` | Real MIDI, Art-Net and OSC devices, each turned on with `CLASP_TEST_MIDI`, `CLASP_TEST_ARTNET` or `CLASP_TEST_OSC` |
| `p2p-connection-tests` | P2P connections |
| `crypto-interop-tests`, `crypto-client-tests`, `crypto-e2e-tests` | E2E encryption, in process and through a router |
| `defra-sync-tests` | DefraDB-backed state synchronization |
| `proof-tests`, `conformance-report` | Protocol checks and a conformance report |
| `real-benchmarks`, `latency-benchmarks`, `gesture-coalescing-benchmarks`, `rendezvous-benchmarks`, `clock-sync-benchmark`, `resilience-benchmark`, `cold-start-benchmarks`, `memory-benchmarks`, `sustained-load-benchmarks`, `fanout-load`, `protocol-comparison` | Benchmarks. For router and cluster load, use [`clasp-bench`](../tools/clasp-bench) |
| `debug-benchmark`, `debug-subscription`, `debug-snapshot`, `debug-late-joiner`, `verify-patterns` | Debugging aids |

### Run Benchmarks
```bash
cargo bench -p clasp-e2e
```

## Test Categories

### OSC Tests
- `OSC: Receive float from external sender`
- `OSC: Receive integer from external sender`
- `OSC: Receive string from external sender`
- `OSC: Receive blob from external sender`
- `OSC: Receive multiple arguments`
- `OSC: Send message to external receiver`
- `OSC: Handle bundle with timestamp`
- `OSC: Full encode/decode roundtrip`
- `OSC: High-rate message handling (1000 msgs)`

### MIDI Tests
- `MIDI: Parse Control Change messages`
- `MIDI: Parse Note On messages`
- `MIDI: Parse Note Off messages`
- `MIDI: Parse Program Change messages`
- `MIDI: Parse Pitch Bend messages`
- `MIDI: Parse SysEx messages`
- `MIDI: Parse Channel Pressure messages`
- `MIDI: Parse Poly Pressure messages`
- `MIDI: Generate valid MIDI messages`
- `MIDI: Check virtual port support`

### Art-Net Tests
- `Art-Net: Parse ArtDmx packets`
- `Art-Net: Generate valid ArtDmx packets`
- `Art-Net: Generate and parse ArtPoll`
- `Art-Net: Generate and parse ArtPollReply`
- `Art-Net: Handle multiple universes`
- `Art-Net: DMX value range 0-255`
- `Art-Net: Sequence number handling`
- `Art-Net: UDP roundtrip`

### CLASP Protocol Tests
- `CLASP: Message encoding (Hello)`
- `CLASP: Message decoding (Welcome)`
- `CLASP: All message types encode/decode`
- `CLASP: All value types`
- `CLASP: QoS levels in frames`
- `CLASP: Timestamp in frames`
- `CLASP: Address wildcard matching`
- `CLASP: Bundle message handling`
- `CLASP: Subscription pattern handling`
- `CLASP: State revision handling`

### Security Tests
- `Security: JWT token generation`
- `Security: JWT token validation`
- `Security: Read scope enforcement`
- `Security: Write scope enforcement`
- `Security: Address constraints (range)`
- `Security: Rate limit constraints`
- `Security: Expired token rejection`
- `Security: Invalid signature rejection`
- `Security: Wildcard scope patterns`
- `Security: Scope intersection`

### Load Tests
- `Load: Encoding throughput (10K msgs)`: fails below 50k msg/s
- `Load: Decoding throughput (10K msgs)`: fails below 50k msg/s
- `Load: Roundtrip throughput (5K msgs)`: fails below 20k msg/s
- `Load: Large payload (near 64KB limit)`
- `Load: Many small messages (50K)`: fails below 100k msg/s
- `Load: Concurrent encoding (4 threads)`: fails below 100k msg/s
- `Load: Memory stability (100K msgs)`
- `Load: Latency distribution (1K samples)`: fails at p99 over 1 ms

## Dependencies

External libraries used to verify interoperability:
- `rosc`: OSC protocol implementation
- `midir`: MIDI I/O library
- `artnet_protocol`: Art-Net protocol implementation
- `rumqttc`, `mqttbytes`: MQTT client and packets, for the broker tests
- `jsonwebtoken`: JWT library for security testing
- `hdrhistogram`: Latency percentiles
- `criterion`: Benchmarking framework

## Output Example

The shape of the output; each line's time is that test's duration on the machine that ran it.

```
   _____ _        _    ____  ____
  / ____| |      / \  / ___||  _ \
 | |    | |     / _ \ \___ \| |_) |
 | |____| |___ / ___ \ ___) |  __/
  \_____|_____/_/   \_\____/|_|

  Integration Test Suite v0.1.0
  Proving the protocol is REAL

============================================================
CLASP TEST SUITE RESULTS
============================================================

[PASS] OSC: Receive float from external sender (<ms>ms)
[PASS] OSC: Send message to external receiver (<ms>ms)
[PASS] MIDI: Parse Control Change messages (<ms>ms)
[PASS] CLASP: All message types encode/decode (<ms>ms)
[PASS] Security: JWT token validation (<ms>ms)
[PASS] Load: Encoding throughput (10K msgs) (<ms>ms)
...

===========================================================================
SUMMARY: Total: 55 | Passed: 55 | Failed: 0
===========================================================================
```
