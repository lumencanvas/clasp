---
title: OSC Bridge
description: Bridge OpenSound Control to CLASP
order: 2
---

# OSC Bridge

Bridge OpenSound Control (OSC) messages to CLASP. OSC addresses map directly to CLASP paths under the `/osc` namespace, making existing OSC-based tools (TouchOSC, Max/MSP, SuperCollider, Ableton Live) work with CLASP without reconfiguration.

## Quick Start

**Standalone bridge**: runs as a separate process and connects to a router:

```bash
clasp bridge -b osc -a 0.0.0.0:8000 -r ws://localhost:7330
```

**Embedded in relay**: runs inside the relay process:

```bash
clasp-relay --osc-port 8000
```

Both accept OSC messages on UDP port 8000 and route them into the CLASP address space. The relay needs the `osc-server` build feature for `--osc-port` (its Docker image has it; a plain `cargo build` does not, and ignores the flag). OSC over TCP is not supported.

## Address Mapping

OSC addresses map one-to-one to CLASP paths by prepending the namespace prefix (default `/osc`):

| OSC Address | CLASP Address |
|---|---|
| `/synth/volume` | `/osc/synth/volume` |
| `/mixer/ch/1/fader` | `/osc/mixer/ch/1/fader` |
| `/cue/go` | `/osc/cue/go` |

The mapping is bidirectional:

- **Inbound**: OSC messages arriving on the listen port are translated to CLASP signals and forwarded to the router.
- **Outbound**: values set under `/osc/**` by other clients are translated back to OSC messages and sent to the address given with `--output`. Without `--output` the standalone bridge only receives.

```bash
clasp bridge -b osc -a 0.0.0.0:8000 --output 192.168.1.20:9000 -r ws://localhost:7330
```

## Value Mapping

OSC argument types map to CLASP value types on the way in:

| OSC Type | Tag | CLASP Type |
|---|---|---|
| float32 | `f` | f64 |
| int32 | `i` | i64 |
| string | `s` | string |
| blob | `b` | bytes |
| True / False | `T` / `F` | bool |
| double | `d` | f64 |
| int64 | `h` | i64 |

**Multi-argument messages**: OSC messages with multiple arguments are mapped to a CLASP array value. For example, `/color 255 0 128` becomes `[255, 0, 128]` at `/osc/color`.

**Sending OSC**: on the way out, integers go as int64 (`h`) and floats as double (`d`), whatever type they arrived as, so a fader that sent float32 gets back a double. Some OSC software reads only `i` and `f`; check the receiver accepts `h` and `d`. Arrays become one argument per element, maps a JSON string, and null a message with no arguments.

**OSC bundles**: an OSC bundle becomes a CLASP bundle of SETs, with nested bundles flattened into it. The router applies a bundle all or none: if one of its SETs is refused (for example by the token's scopes), none is applied. A bundle timed "immediately", which is what most OSC senders send, is applied when it arrives. A bundle with a timetag in the future is held until then, by the router's clock, so sender and router clocks should agree; one more than an hour ahead is refused with ERROR 101. Subscribers receive each SET of the bundle on its own.

## Configuration

With `clasp bridge -b osc`:

| Flag | Default | Description |
|---|---|---|
| `-a`, `--addr` | `0.0.0.0:9000` | UDP address to listen on |
| `--output` | none | UDP address to send OSC to |
| `-o namespace=` | `/osc` | Address prefix, for example `-o namespace=/stage` |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

The standalone bridge uses UDP. With `-o namespace=/stage`, `/fader1` arrives at `/stage/fader1`, and values set under `/stage` go out. In the Bridge app these are the Output Address and Namespace fields. From Rust, use `OscBridgeConfig` in the `clasp-bridge` crate (`osc` feature). The relay's embedded adapter takes `--osc-namespace`.

## Embedded Mode

Run the OSC bridge inside the relay process for lower latency and simpler deployment:

```bash
clasp-relay --osc-port 8000 --osc-namespace /osc
```

In embedded mode, the bridge shares the relay's state store directly. There is no network hop between the bridge and the router. This is the recommended setup when the relay and OSC devices are on the same network.

Embedded mode maps addresses and incoming values as standalone mode does, with two differences. It only receives: the relay sends nothing back to OSC senders, so use a standalone bridge with `--output` to drive OSC devices. And it applies the messages of a bundle one at a time, each checked on its own, so a refused message does not stop the others.

Each UDP source address (IP and port) is one session. The embedded server keeps at most 1024 sessions, and at most 16 from one IP; packets from a new source past either are dropped. Bundles may nest at most 8 deep; a deeper packet is dropped whole. Code that embeds the router sets the caps with `max_sessions` and `max_sessions_per_ip` in `OscServerConfig`.

## Troubleshooting

**No messages received**
- Verify the listen address matches what your OSC sender is targeting (`-a 0.0.0.0:8000`). `clasp osc -p 8000` prints what arrives, without a router, to check the sender.
- Check firewall rules: the UDP port must be open for inbound traffic.
- Confirm the sender uses UDP.

**Namespace mismatch**
- If the relay runs with a custom `--osc-namespace`, CLASP clients must subscribe to that namespace (e.g., `/stage/osc/**` instead of `/osc/**`)

**Messages received but not forwarded**
- The bridge prints `Connected` once it reaches the router; if it exits with a connection error, check the `-r` URL and that the relay is running.
- Look at bridge logs for details: `clasp --log-level debug bridge -b osc -a 0.0.0.0:8000`

**A bundle's values do not appear**
- The router applies a bundle all or none. If the bridge's token may not write one of the bundle's addresses, the whole bundle is refused; check the token's scopes cover every address in it.
- A bundle arrives late or never: its timetag is in the future by the router's clock, or more than an hour ahead (ERROR 101). Check that the sender's clock agrees with the router's, or time bundles "immediately".

## Next Steps

- [TouchOSC to lights](touchosc-to-lights.md): a walkthrough from a fader to a fixture
- [MIDI Bridge](midi.md): bridge MIDI controllers and instruments
- [Protocol Bridges Overview](../protocols/README.md)
