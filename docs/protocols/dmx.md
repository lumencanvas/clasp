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

## In the Bridge app

Add a connection, choose **DMX**, then pick the serial port, the interface and the universe. The app lists the serial ports it finds. If the interface is not plugged in, or the port is wrong, the connection fails to start with the port's error instead of running silently. If the interface is unplugged while running, the bridge reports an error and keeps trying to reopen it every second.

## Addresses

A SET to `/dmx/{universe}/{channel}` sets that channel. Channels run from 1 to 512; values are rounded and clamped to 0 to 255. SETs for another universe, or outside the namespace, are ignored.

| Address | Value | Effect |
|---|---|---|
| `/dmx/0/1` | `255` | Channel 1 of universe 0 full |
| `/dmx/0/512` | `127.6` | Channel 512 of universe 0 at 128 |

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
| `interface_type` | `virtual` | See the table above. The Bridge app defaults to `enttec-pro`. |
| `universe` | `0` | The universe number in the addresses. |
| `namespace` | `/dmx` | Address prefix. |
| `refresh_rate` | `44` (app: `40`) | Frames per second, above 0 and at most 44. |

## Troubleshooting

**The connection fails to start**
- The error names the port. Check it is the interface's port and that nothing else (another app, a second bridge) has it open.
- On Linux, add your user to the `dialout` group: `sudo usermod -aG dialout $USER`, then log out and in.
- On macOS and Windows, install the FTDI VCP driver if the interface does not show up as a serial port.

**Fixtures flicker with an Open DMX or FTDI cable**
- The host sets the frame timing for these cables, so a busy machine can disturb it. Lower the refresh rate, or use an ENTTEC DMX USB Pro style widget, which times the signal itself.

**Nothing happens**
- Check the universe in the addresses matches the bridge's universe.
- Check the DMX cable and the fixtures' start addresses.

## Next Steps

- [sACN Bridge](sacn.md): DMX over the network with multicast
- [Art-Net Bridge](artnet.md): DMX over Ethernet
- [Protocol Bridges Overview](../protocols/README.md)
