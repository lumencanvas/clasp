---
title: CAN Gateway
description: Read and send CAN bus signals as CLASP params, from a DBC file, through an slcan serial adapter, a TCP serial server or SocketCAN on Linux
order: 23
---

# CAN Gateway

Read the signals on a CAN bus as CLASP params, and send frames to it. CAN is the bus inside vehicles, test benches, agricultural and construction machines, battery systems, robots and much industrial equipment. The bus carries frames by identifier, and a DBC file says which bits of which frame are which signal: the engine speed, a temperature, a gear. Give the gateway the bus's DBC file and every signal in it becomes a point, decoded as each frame arrives. How points, status, quality and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to CAN. For a J1939 bus (trucks, buses, farm and construction machines, gensets), the [J1939 Gateway](j1939.md) reads messages by parameter group from any node, and every node's trouble codes.

The DBC parser is the [`can-dbc`](https://crates.io/crates/can-dbc) crate, and SocketCAN comes from [`socketcan`](https://crates.io/crates/socketcan).

## Quick Start

With an slcan adapter (a CANable, USBtin, CANUSB or one of the many like them) on a USB port, and the bus's DBC file:

```bash
clasp bridge -b can -a /dev/ttyACM0 -o namespace=/car -o bitrate=500000 -o dbc=@engine.dbc
```

Every signal of the DBC file is a point at its message's name and its own: `/car/enginedata/enginespeed`, `/car/enginedata/gear`. Units, ranges and comments come from the file. `/car/_status` says whether the adapter is open. The gateway sets the adapter to the bit rate and opens it, then publishes each signal as its frames arrive, so nothing is polled.

To try it without a bus, run the simulated engine and dashboard that come with the crate. It is an slcan adapter on a TCP port, and prints its own DBC file:

```bash
cargo run -p clasp-industrial --example can_sim --features can -- --dbc > engine.dbc
cargo run -p clasp-industrial --example can_sim --features can
clasp bridge -b can -a tcp://127.0.0.1:4001 -o namespace=/car -o dbc=@engine.dbc
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **CAN bus**, then load the DBC file), or in the Bridge app under **PLC or industrial gear**, **CAN bus**, where loading a DBC file fills the points table with every signal.

## Interfaces

The address says how the gateway is on the bus:

| Address | Interface |
|---|---|
| `/dev/ttyACM0`, `/dev/tty.usbmodem1101`, `COM3` | An slcan adapter on a serial port, set to `bitrate` |
| `slcan:/dev/ttyUSB0` | The same, said outright |
| `tcp://10.0.0.5:4001` | An slcan adapter behind a TCP serial server (ser2net in raw mode, or a serial device server) |
| `can0`, `vcan0`, `socketcan:can0` | A SocketCAN interface, on Linux only; its bit rate is set with `ip link set can0 up type can bitrate 500000` |

Only classic CAN frames (up to 8 bytes) are taken; CAN FD is not yet.

## Sources

With a DBC file and no points, every signal is a point, read only. To bring in only some, or to write any, list them; a source is a signal of the DBC file, or one written out as a DBC writes it:

| Source | Meaning |
|---|---|
| `EngineData.EngineSpeed` | Signal EngineSpeed of message EngineData in the DBC file |
| `0x100.EngineSpeed` | The same, naming the message by its frame identifier |
| `0x123 8\|16@1- (0.1,0)` | 16 bits from bit 8 of frame 0x123, Intel order (`@1`, little endian), signed (`-`), a tenth a step |
| `0x18FEF1FE 24\|8@0+` | 8 bits of an extended frame in Motorola order (`@0`, big endian), unsigned, factor 1 |
| `0x100x 0\|1@1+` | A 29 bit (extended) frame with a small identifier: `x` after it |

Frame identifiers above 0x7FF are extended; DBC files write those with their top bit set (2566844926 for 0x18FEF1FE), which the gateway takes too. Bits are numbered as DBC files number them: 0 to 7 in the first byte, 8 to 15 in the next, and so on, with a Motorola signal's start bit its most significant one.

A signal's value is its raw bits times its factor plus its offset:

| Signal | Value |
|---|---|
| One unsigned bit, factor 1 and offset 0 | A bool |
| Named values (`VAL_` in the DBC file) | Their name as text, such as `D`; a raw value with no name, its number as text |
| A whole factor and offset | A whole number |
| Anything else, and IEEE floats (`SIG_VALTYPE_`) | A number |

Multiplexed signals (`m1`, `m2` after the name in the DBC file) are published only from frames whose multiplexer switch has their value.

A message the DBC file gives a cycle time (`GenMsgCycleTime`) that is not heard for three times that long makes its signals uncertain, with the reason, until it is heard again. `stale_ms` sets one wait for every message, and 0 turns this off.

## Writes

With `writes` on, a SET of a `write` or `readwrite` point sends its message once. The frame is the message as last heard, or as last sent, with the signal's bits replaced, and with the multiplexer switch set for a multiplexed signal; a message never heard starts from zeros. The bus does not give a sender its own frame back, so the gateway publishes the message's signals as sent. A value is refused before anything is sent if it is not a step of the signal's factor, falls outside its DBC range or its bits, or is not one of its named values. An slcan adapter that answers a frame with BEL (it is listening only, or the bus is off) counts as refused.

Writes send once. A node that expects a message every cycle needs something sending it every cycle; the gateway does not repeat frames by itself.

## Options

| Option | Default | Meaning |
|---|---|---|
| `dbc` | | The DBC file's text (`-o dbc=@file.dbc` reads it from a file) |
| `bitrate` | 500000 | The bus's bit rate, which an slcan adapter is set to: 10, 20, 50, 100, 125, 250, 500 or 800 kbit/s or 1 Mbit/s |
| `listen_only` | false | Open an slcan adapter listening only: it sends nothing, not even the acknowledgements other nodes need |
| `stale_ms` | three cycle times | How long a message may go unheard before its signals are uncertain; 0 never |
| `serial_baud` | 115200 | The serial port's speed, for adapters that are not USB |
| `timeout_ms` | 2000 | How long to wait for the adapter |

## When Something Is Wrong

- **`_status` says `down`, the adapter did not answer**: the port is wrong, or another program (a CAN tool, a terminal) has it open. On Linux, the user needs to be in the `dialout` group to open `/dev/ttyACM0`.
- **Up, but no values arrive**: the bit rate is not the bus's, or the adapter is not on the bus (CAN high and low swapped, no termination). An adapter at the wrong rate sees nothing; on SocketCAN, `ip -details link show can0` shows its rate and error counters.
- **Some signals never arrive**: no node sends their message, or the frame identifiers in the DBC file are not the ones on this bus. A multiplexed signal arrives only with its multiplexer value.
- **Numbers look wrong**: the DBC file is for another variant of the device, or a signal's byte order is wrong in it. Check one frame by hand with `candump` (SocketCAN) against the file.
- **The other nodes report errors when the gateway starts**: with `listen_only` on, the adapter sends no acknowledgements, so on a bus where it is the only other node, frames go unacknowledged. Turn it off there.
- **A write is refused by the adapter**: the adapter is listening only, or the bus is off after too many errors; reconnecting resets it.
- **SocketCAN on macOS or Windows**: SocketCAN is Linux only. Use an slcan adapter on a serial port there.
