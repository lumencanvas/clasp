# clasp-cli

Command-line interface for CLASP protocol routers and connections.

Which crate do you need? See the [table in the Rust SDK guide](https://docs.clasp.to/sdk/rust#which-crate-do-i-need).

## Installation

```bash
cargo install clasp-cli
```

Or build from source:

```bash
git clone https://github.com/lumencanvas/clasp.git
cd clasp
cargo install --path crates/clasp-cli
```

It needs Rust 1.95 or later, for the BACnet bridge's crates.

## Commands

### Run a Router

`clasp` does not include a router. Run [`clasp-relay`](../../deploy/relay/README.md),
which serves WebSocket on port 7330 by default:

```bash
cd deploy/relay
cargo run --release
```

`clasp server` is a debug listener, not a router: it accepts connections and
prints the frames it receives (and echoes TCP frames back), but routes nothing.
It serves QUIC on port 7331 by default:

```bash
# Debug listener, WebSocket on port 7330
clasp server --protocol websocket --bind 0.0.0.0 --port 7330
```

### Run a Protocol Bridge

`clasp bridge` connects one protocol to a CLASP router. What it receives from
its protocol is sent to the router under the protocol's namespace, and SETs the
router delivers under that namespace go out through the protocol.

```bash
# OSC on UDP 9000 into the router at ws://localhost:7330
clasp bridge -b osc

# MQTT broker topics into the router
clasp bridge -b mqtt -a broker.local:1883 -o 'topics=["sensors/#"]'

# HTTP REST API on 127.0.0.1:3000 (pass -a 0.0.0.0:3000 to expose it)
clasp bridge -b http

# WebSocket server on 127.0.0.1:8080 (pass -a 0.0.0.0:8080 to expose it)
clasp bridge -b websocket

# A router that requires a token
clasp bridge -b osc -r wss://relay.example.com --token "$CLASP_TOKEN"
```

Protocols: `osc`, `midi`, `artnet`, `sacn`, `dmx`, `mqtt`, `websocket`, `http`,
`socketio`. To connect two protocols, run one bridge for each against the same
router. See the [`clasp bridge` reference](../../docs/reference/clasp-cli.md#clasp-bridge)
for every flag, the default address of each protocol and its options.

### Protocol Monitors

`clasp osc`, `clasp mqtt`, `clasp websocket` and `clasp http` listen on their
protocol and print what they receive. They do not connect to a router; use
`clasp bridge` for that.

```bash
# Print OSC messages arriving on UDP 9000
clasp osc --port 9000

# Print MQTT messages from a broker
clasp mqtt --host localhost --port 1883 --topic "sensors/#"
```

### Publish/Subscribe

```bash
# SET a value (VALUE is parsed as JSON, otherwise taken as a string)
clasp pub /lights/brightness 0.75

# Publish an event instead of a SET
clasp pub /cues/go '{"cue": 12}' --event

# Print one line per update, ADDRESS VALUE with the value as JSON, until Ctrl-C
clasp sub "/lights/**"
```

Both connect to `-s/--server` (default `ws://localhost:7330`, or the
`CLASP_ROUTER` environment variable) and send `--token` (or `CLASP_TOKEN`) if
the router requires one.

### Info

```bash
# Show version and system info
clasp info
```

## Key Management

Generate and inspect Ed25519 keypairs used for capability tokens and entity identity:

```bash
# Generate a new keypair (hex-encoded, saved with 0600 permissions)
clasp key generate --out root.key

# Show the public key
clasp key show root.key

# Show in did:key format
clasp key show root.key --format did
```

## Capability Token Commands

Create, delegate, inspect, and verify Ed25519 capability tokens (requires `caps` feature):

```bash
# A bearer token a client presents to a relay, valid for 30 days
clasp token cap create --key root.key --subject sensor-42 \
  --scopes "write:/devices/sensor-42/**" --expires 30d

# To let someone else issue tokens, grant them a token to their public key
clasp key generate --out ops.key
GRANT=$(clasp token cap create --key root.key --subject ops \
  --scopes "write:/lights/**" --audience $(clasp key show ops.key))

# The holder of ops.key delegates a narrower bearer token from the grant
clasp token cap delegate "$GRANT" --key ops.key --scopes "write:/lights/zone1/**" --expires 7d

# Inspect a token (decode without validation)
clasp token cap inspect <token>

# Verify a token against a trust anchor (signing key file or public key hex)
clasp token cap verify <token> --trust-anchor root.key
```

A token without `--audience` is a bearer token: a relay accepts it, but it
cannot be delegated. A token with `--audience` is a grant: a relay refuses it,
and only the holder of the audience key can delegate from it. Delegated tokens
made by clasp 4.5 or earlier are rejected; issue a grant and delegate again.

**Scope format:** `action:pattern` where action is `admin`, `write`, `read` or
`federation` (for a federation peer's namespaces), and pattern is a CLASP
address with optional wildcards. A write scope can be
limited to signal types: `write[param]:/mixer/**`, `write[event|stream]:/input/**`.

**Delegation rules:** A child scope must be covered by a parent scope. `admin`
covers any action; `write` covers only `write` (a relay allows neither GET nor
SUBSCRIBE with `write`, so `write` cannot delegate `read`); `read` covers only `read`. The
subject set on the root token stays the same through the chain, and a child
cannot outlive its parent. A token without a subject is refused on any path an
app config write rule covers, so issue tokens with `--subject` when the relay
uses write rules.

## Entity Token Commands

Generate entity keypairs and mint entity tokens (requires `registry` feature):

```bash
# Generate an entity keypair with metadata
clasp token entity keygen --out sensor.key --name "Sensor A" --entity-type device

# Mint an entity token from a keypair
clasp token entity mint --key sensor.key

# Inspect an entity token
clasp token entity inspect <token>
```

**Entity ID format:** `clasp:<base58>` derived from the Ed25519 public key.

## Options

| Flag | Description |
|------|-------------|
| `-l, --log-level` | Log level: `trace`, `debug`, `info`, `warn`, `error` (default `info`) |
| `--json-logs` | Output logs as JSON |
| `-c, --config` | Path to a configuration file. Accepted, but no command reads it yet |

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.

---

Maintained by [LumenCanvas](https://lumencanvas.studio) | 2026
