---
title: Art-Net Bridge
description: Bridge Art-Net DMX over Ethernet to CLASP
order: 5
---

# Art-Net Bridge

Bridge Art-Net (DMX over Ethernet) to CLASP. Art-Net universe and channel pairs map to CLASP addresses, allowing lighting fixtures, media servers, and console software to be controlled through the CLASP signal graph.

## Quick Start

Start a CLASP router, then the bridge:

```bash
clasp bridge -b artnet -r ws://localhost:7330
```

The bridge listens for Art-Net on the default port (6454/UDP) and sends channel values to the router. To also send Art-Net, give the node or console to send to:

```bash
clasp bridge -b artnet --output 10.0.0.50:6454 -r ws://localhost:7330
```

You can also add an Art-Net connection in the Bridge app.

## Address Mapping

Art-Net universe/channel pairs map to CLASP addresses under the `/artnet` namespace:

| Art-Net | CLASP Address |
|---|---|
| Universe 0, Channel 1 | `/artnet/0/1` |
| Universe 0, Channel 512 | `/artnet/0/512` |
| Universe 1, Channel 1 | `/artnet/1/1` |
| Universe 15, Channel 256 | `/artnet/15/256` |

- Channels range from 1 to 512 per universe.
- Values received are integers 0 to 255.
- Only channels that changed since the previous frame are sent to CLASP, so a steady universe costs nothing after its first frame.

With `--output`, setting `/artnet/0/100` to `200` in CLASP makes the bridge send an Art-Net packet with universe 0, channel 100 at 200. Every number is a level, as on the DMX bridge: integers and floats alike are rounded and clamped to 0 to 255, so `200`, `200.0` (what JavaScript sends) and `199.6` all send 200, and `1.0` is level 1, not full. A value that is not a number sets the channel to 0. (sACN differs: there a float is a fraction of full.)

## Configuration

| Flag or option | Default | Description |
|---|---|---|
| `-a`, `--addr` | `0.0.0.0:6454` | UDP address to listen on |
| `--output` | none | Address to send Art-Net to. Without it the bridge only receives. |
| `-o universe=` | all | Bridge only this universe. Alone, it is the whole port address (0 to 32767); with `subnet` or `net`, the universe within the subnet (0 to 15) |
| `-o subnet=` | 0 | Art-Net subnet, 0 to 15 |
| `-o net=` | 0 | Art-Net net, 0 to 127 |
| `-o namespace=` | `/artnet` | Address prefix, for example `-o namespace=/stage` |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

The universe in an address is the whole port address, `net * 256 + subnet * 16 + universe`. With `-o subnet=1 -o universe=2` the bridge carries `/artnet/18/1` to `/artnet/18/512`. Consoles that number universes from 1 call `/artnet/0` universe 1.

In the Bridge app, set the Output Address field to send. From Rust, `ArtNetBridgeConfig` in the `clasp-bridge` crate (`artnet` feature) takes a list of universes and the namespace.

## Performance

Art-Net sends full 512-channel frames at up to 44 Hz per universe. Because the bridge sends only changed channels, traffic to the router follows how much the show changes, not the frame rate. Pixel mapping, where most channels change every frame, can produce up to 512 SETs per universe per frame; bridge only the universes you need with `-o universe=`.

## Troubleshooting

**No Art-Net data received**
- Art-Net uses UDP port 6454. Only one program on a machine can listen on it; stop other Art-Net software or bind another address with `-a`.
- Use a packet sniffer to confirm Art-Net packets are arriving: `tcpdump -i en0 udp port 6454`

**Too much traffic**
- Bridge only the universe you need with `-o universe=`.

**Value range mismatch**
- Values are levels 0 to 255. Sources such as OSC faders send 0.0 to 1.0, which the bridge reads as levels 0 and 1; scale them by 255 in a [relay rule](touchosc-to-lights.md) (the relay must be built with the `rules` feature, as its Docker image is), a Bridge app route or the client.

## Next Steps

- [TouchOSC to lights](touchosc-to-lights.md): a walkthrough from a fader to a fixture
- [DMX Bridge](dmx.md): DMX-512 out of a USB interface
- [sACN Bridge](sacn.md): multicast alternative to Art-Net
- [Protocol Bridges Overview](../protocols/README.md)
