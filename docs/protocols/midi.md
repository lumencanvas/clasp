---
title: MIDI Bridge
description: Bridge MIDI to CLASP
order: 3
---

# MIDI Bridge

Bridge MIDI to CLASP signals. Control Change, Note On/Off, Program Change, Pitch Bend, clock and transport messages become CLASP addresses and values, so MIDI controllers and instruments can take part in the CLASP signal graph.

## Quick Start

Start a CLASP router, then the bridge:

```bash
clasp bridge -b midi -r ws://localhost:7330
```

With no ports given the bridge opens the first MIDI input and the first MIDI output. To pick them, give part of each port's name:

```bash
clasp bridge -b midi -a "Launchpad Pro" --output "Launchpad Pro" -r ws://localhost:7330
```

You can also add a MIDI connection in the Bridge app, which lists the ports it finds.

## Address Mapping

Addresses are under `/midi/default` (the namespace, then the device segment). Channels are numbered 0 to 15, as on the wire.

| MIDI Message | CLASP Address | Signal | Value |
|---|---|---|---|
| Control Change | `/midi/default/ch/{channel}/cc/{controller}` | Param (SET) | 0 to 127 |
| Note On / Off | `/midi/default/ch/{channel}/note` | Event | `{note, velocity, on}` |
| Program Change | `/midi/default/ch/{channel}/program` | Event | 0 to 127 |
| Pitch Bend | `/midi/default/ch/{channel}/bend` | Param (SET) | -8192 to 8191, centre 0 |
| Clock | `/midi/default/clock` | Event | none |
| Start, Continue, Stop | `/midi/default/transport` | Event | `"start"`, `"continue"`, `"stop"` |

Values are the raw MIDI numbers. Sources such as OSC faders send 0.0 to 1.0; scale them in a [relay rule](touchosc-to-lights.md) (the relay must be built with the `rules` feature, as its Docker image is), a Bridge app route or the client.

A Note On with velocity 0 arrives with `on: false`, as MIDI treats it as a Note Off.

## Sending MIDI

The bridge sends MIDI out of its output port for values set or emitted under `/midi` by other clients:

| Address | Value | Sends |
|---|---|---|
| `.../ch/{channel}/cc/{controller}` | integer, clamped to 0 to 127 | Control Change |
| `.../ch/{channel}/bend` | integer, -8192 to 8191 | Pitch Bend |
| `.../ch/{channel}/program` | integer | Program Change |
| `.../ch/{channel}/note` | `{note, velocity, on}` (`on` defaults to velocity above 0) | Note On or Off |

The device segment is optional on output: `/midi/ch/0/cc/7` and `/midi/default/ch/0/cc/7` both send CC 7 on channel 0. A value the bridge just received from its input is not sent back out.

## Configuration

| Flag | Default | Description |
|---|---|---|
| `-a`, `--addr` | first input | Input port: part of its name |
| `--output` | first output | Output port: part of its name |
| `-o namespace=` | `/midi` | Address prefix, for example `-o namespace=/synth` |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

Two MIDI bridges with the same namespace write the same addresses, and each sends every value under it to its output. To drive two devices separately, give each bridge its own namespace, for example `-o namespace=/launchpad` and `-o namespace=/synth`. The device segment is always `default` from `clasp bridge` and the Bridge app.

From Rust, `MidiBridgeConfig` in the `clasp-bridge` crate (`midi` feature) also sets the device segment; `MidiBridge::list_input_ports()` and `list_output_ports()` list the ports. The device segment only tells inputs apart: output ignores it, so a bridge sends every value under its namespace.

## Troubleshooting

**No MIDI devices found**
- Check that the device is connected and recognized by the OS.
- On Linux, ensure the user may access `/dev/snd/*` or is in the `audio` group.
- On macOS, virtual MIDI ports (IAC Driver) must be enabled in Audio MIDI Setup.

**Values look wrong**
- Values are raw MIDI numbers (0 to 127, pitch bend centred on 0), and channels start at 0.

**Feedback loops**
- If the output port feeds back into the input (the same controller, or a MIDI thru), a value can circle. Use separate ports, or turn off local echo on the controller.

## Next Steps

- [MQTT Bridge](mqtt.md): bridge MQTT topics and messages
- [Protocol Bridges Overview](../protocols/README.md)
