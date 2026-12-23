---
title: DMX Bridge
description: Drive DMX-512 fixtures from CLASP through a USB DMX interface
order: 6
---

# DMX Bridge

The DMX bridge sends one DMX-512 universe out of a USB DMX interface. Setting a CLASP address sets a channel, and the bridge sends the whole universe to the fixtures at the refresh rate, as DMX expects. It is output only.

For DMX over a network, use the [Art-Net](artnet.md) or [sACN](sacn.md) bridge instead.

## Supported interfaces

| Interface | Setting | How it works |
|---|---|---|
| ENTTEC DMX USB Pro and compatible widgets | `enttec-pro` | The widget generates the DMX signal; the bridge sends it one "Send DMX" message per frame. |
| ENTTEC Open DMX USB, plain FTDI USB to DMX cables | `open-dmx` (or `ftdi`) | The bridge drives the line itself: 250000 baud, 8N2, a break and mark-after-break before each frame. Timing depends on the host, so a Pro-style widget is the more reliable choice. |
| None | `virtual` | No hardware. Useful for testing a show without fixtures. |

RDM and DMX input are not supported.

## Quick Start

Start a CLASP router, then the bridge with the interface's serial port and type:

```bash
clasp bridge -b dmx -a /dev/tty.usbserial-EN123456 -o interface=enttec-pro -r ws://localhost:7330
clasp pub /dmx/0/1 255
```

`-a` is required. Without `-o interface=`, `clasp bridge` uses `virtual`, which opens no hardware: the bridge starts and reports no error, but no light comes on. Other options are `-o universe=`, `-o refresh_rate=` and `-o namespace=`.

## In the Bridge app

Add a connection, choose **DMX**, then pick the serial port, the interface and the universe. The app lists the serial ports it finds, and a new connection starts on the ENTTEC DMX USB Pro. If the interface is not plugged in, or the port is wrong, the connection shows the port's error instead of running. If the interface is unplugged while running, the bridge reports an error and keeps trying to reopen it every second.

A DMX connection saved before the app offered the interface choice has none, and keeps running virtual (no hardware) as it did. Edit it and pick the interface to drive fixtures.

## Addresses

A SET to `/dmx/{universe}/{channel}` sets that channel. Channels run from 1 to 512. Every number is a level: integers and floats alike are rounded and clamped to 0 to 255, so a JavaScript `128` (sent as a float) is 128, and `1.0` is level 1, not full. To drive a channel from a 0 to 1 value, scale it by 255 first. A value that is not a number sets the channel to 0. SETs for another universe, or outside the namespace, are ignored; the namespace ends at a `/`, so `/dmx0/7` is not `/dmx/0/7`.

| Address | Value | Effect |
|---|---|---|
| `/dmx/0/1` | `255` | Channel 1 of universe 0 full |
| `/dmx/0/512` | `127.6` | Channel 512 of universe 0 at 128 |
| `/dmx/0/2` | `1.0` | Channel 2 of universe 0 at 1 |

Art-Net reads values the same way. sACN does not: there a float is a fraction of full.

One bridge drives one universe on one interface. Use one bridge per interface for more universes.

## From Rust

The bridge is in the `clasp-bridge` crate behind the `dmx` feature:

```rust
use clasp_bridge::{Bridge, DmxBridge, DmxBridgeConfig, DmxInterfaceType};

let mut bridge = DmxBridge::new(DmxBridgeConfig {
    port: Some("/dev/tty.usbserial-EN123456".into()),
    interface_type: DmxInterfaceType::EnttecPro,
    universe: 0,
    namespace: "/dmx".into(),
    refresh_rate: 40.0,
});
let events = bridge.start().await?;
bridge.set_channel(1, 255);
```

`DmxBridge::list_ports()` lists the serial ports on the machine.

## Configuration

| Field | Default | Description |
|---|---|---|
| `port` | none | Serial port of the interface: `/dev/tty.usbserial-*` on macOS, `/dev/ttyUSB*` on Linux, `COM3` and the like on Windows. Not needed for `virtual`. |
| `interface_type` | `virtual` | See the table above. The Bridge app gives new connections `enttec-pro`. |
| `universe` | `0` | The universe number in the addresses. |
| `namespace` | `/dmx` | Address prefix. |
| `refresh_rate` | `44` (`clasp bridge` and the app: `40`) | Frames per second. 1 to 44 for a USB interface (a full DMX frame takes about 23 ms on the wire, so 44 is the most the line carries); any rate from 0.01 for `virtual`. A rate outside these, or not a number, fails the start with an error. |

## Troubleshooting

**The connection fails to start**
- The error names the port. Check it is the interface's port and that nothing else (another app, a second bridge) has it open.
- On Linux, add your user to the `dialout` group: `sudo usermod -aG dialout $USER`, then log out and in.
- On macOS and Windows, install the FTDI VCP driver if the interface does not show up as a serial port.

**Fixtures flicker with an Open DMX or FTDI cable**
- The host sets the frame timing for these cables, so a busy machine can disturb it. The bridge waits at least a frame's wire time after each frame, even when the driver reports the write done early, but cannot correct a host that falls behind. Lower the refresh rate, or use an ENTTEC DMX USB Pro style widget, which times the signal itself.

**Nothing happens**
- With `clasp bridge`, check you gave `-o interface=enttec-pro` (or `open-dmx`). The default is `virtual`, which lights nothing.
- Check the universe in the addresses matches the bridge's universe.
- Check the DMX cable and the fixtures' start addresses.

## Next Steps

- [sACN Bridge](sacn.md): DMX over the network with multicast
- [Art-Net Bridge](artnet.md): DMX over Ethernet
- [Protocol Bridges Overview](../protocols/README.md)
