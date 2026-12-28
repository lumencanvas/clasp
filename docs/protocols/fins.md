---
title: Omron FINS Gateway
description: Read and write Omron CS1, CJ1, CJ2, CP1, CP2, NJ and NX PLCs as CLASP params over FINS/UDP or FINS/TCP
order: 15
---

# Omron FINS Gateway

Read an Omron PLC's memory (data memory, work and holding bits, CIO, timers and counters) as CLASP params, and write the ones you allow. The gateway speaks FINS, the protocol CX-Programmer and Omron's HMIs use, over UDP or TCP to CS1, CJ1, CJ2, CP1, CP2, NJ and NX CPUs, with no driver or Omron software. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to FINS.

The protocol itself comes from the [`fins`](https://crates.io/crates/fins) crate, a Rust library of its own that any program can use.

## Quick Start

Put the points in a file:

```json
[
  { "name": "temp", "source": "D100", "type": "float32", "unit": "C" },
  { "name": "speed", "source": "D110", "unit": "rpm" },
  { "name": "running", "source": "W0.00" },
  { "name": "setpoint", "source": "D120", "access": "readwrite", "range": [0, 1500] }
]
```

Then start the gateway, with the PLC's address and the file:

```bash
clasp bridge -b fins -a 192.168.250.1 -o namespace=/plant/line3 -o points=@points.json
```

`/plant/line3/temp`, `/plant/line3/speed` and the rest appear on the router, and `/plant/line3/_status` says whether the PLC answers. The gateway only reads until it is given `-o writes=true`.

To try it without a PLC, run the one in memory from the repository: a counter in D0, a wave in D10 as a `float32`, and W0.00 on.

```bash
cargo run -p fins --features server --example plc -- 127.0.0.1:9600
clasp bridge -b fins -a 127.0.0.1 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Omron FINS**), or in its bridges file:

```json
{ "id": "line3", "protocol": "fins", "addr": "192.168.250.1", "options": { "namespace": "/plant/line3", "interval_ms": 500, "points": [ { "name": "temp", "source": "D100", "type": "float32" } ] } }
```

## Setting Up the PLC

Omron's Ethernet ports take FINS on UDP port 9600 as they come, so there is often nothing to set. What matters is the node number each frame carries:

- **FINS/UDP** (the default). The gateway takes the last number of the PLC's IP address as the PLC's node (192.168.250.**1** is node 1), and the last number of its own address as its node, as a port set for automatic address conversion (the default) expects. If the PLC's node number is set apart from its address (the node switches on a CJ1 or CS1 Ethernet unit, or **FINS node address** in Sysmac Studio), give it with `-o node=`. A frame to the wrong node goes unanswered, so it shows as a timeout.
- **FINS/TCP** (`-o transport=tcp`). The PLC gives the gateway a node number when it connects and says its own, so no node numbers are needed. Turn on FINS/TCP for the port: in CX-Programmer, the Ethernet unit's **FINS/TCP** tab; on an NJ or NX, Sysmac Studio's **Built-in EtherNet/IP Port Settings**, **FINS Settings**.

Writes need the CPU in MONITOR or RUN mode with writes allowed. On an NJ or NX, FINS reaches only memory that is mapped to the CJ areas (a variable with **AT** `%D100`, or the CJ-compatible memory used for FINS), so map the variables the gateway should see.

## Sources

A source is an address as CX-Programmer writes it:

| Source | What it is |
|---|---|
| `D100`, `DM100` | Data memory: a word |
| `E0_100`, `EC_5` | Extended data memory, by bank (0 to C, in hex) |
| `E100` | Extended data memory, the bank the program last chose (words only) |
| `W10`, `H5`, `A448`, `100`, `CIO100` | Work, holding, auxiliary and CIO words |
| `W10.03`, `H5.15`, `0.01`, `D100.05` | One bit of a word, 00 to 15: a `bool` |
| `T5`, `TIM5`, `C3`, `CNT3` | A timer's or counter's present value, or as a `bool` its completion flag |

A word's point is an `int16` unless its `type` says otherwise: `uint16`, `bcd16`, or a 32-bit `float32`, `int32`, `uint32` or `bcd32` that takes two words, or a 64-bit type that takes four. A 32-bit value is low word first, as the CPU keeps a `DINT` or `REAL` in D100 and D101; leave `order` out. A timer or counter's present value is a `uint16` unless typed: give `bcd16` when the PLC counts timers in BCD, as a CS or CJ does unless set to binary.

A `string` of `length` bytes runs over as many words as it needs, two characters to a word with the first in the high byte, and ends at the first zero byte. A write pads the rest with zeros. Each character is one byte, so a write takes Latin-1 text only.

One bit of a word is read and written on its own: FINS writes a single bit, so the other fifteen stay as the program has them. Completion flags and the auxiliary words below A448 are the CPU's, so they are only read.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/fins` | Where the points live |
| `transport` | `udp` | `udp` or `tcp` (FINS/TCP, which the port must have on) |
| `node` | the last number of the PLC's IP address, or told over TCP | The PLC's FINS node number, 1 to 254 |
| `local_node` | the last number of this computer's address, or given over TCP | This computer's FINS node number |
| `network` | 0 | The PLC's FINS network, for one reached through another |
| `unit` | 0 | The unit in the PLC: 0 is the CPU |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the PLC |
| `timeout_ms` | 3000 | How long to wait for an answer, 100 or more |
| `max_gap` | 0 | Unread words allowed inside one read |
| `max_block` | 999 | The most words one read takes |

The gateway reads nearby words of one area in one request, up to 999. A request the PLC refuses is split, so one bad point marks only itself bad.

## When Something Is Wrong

- **`_status` says `down`: no answer within the timeout**: over UDP, the node numbers do not match: give the PLC's with `node`. Check too that nothing between blocks UDP port 9600, and that the address is the PLC's.
- **`_status` says `down`: connection refused**, over TCP: FINS/TCP is off for the port, or every connection it has is in use.
- **"the PLC refused the FINS/TCP connection"**: the error says why, such as every node number in use. Free a connection, or give `local_node`.
- **A point is bad with "end code 0x1103" or "0x1104"**: the address is past the end of the area in this CPU. Check the area's size for the model.
- **"end code 0x1101"**: the CPU does not have that area, such as an extended memory bank a CP1 lacks.
- **"end code 0x2201" to "0x2205" on writes**: the CPU is in PROGRAM mode or does not allow the write now. Put it in MONITOR or RUN.
- **"end code 0x2101"**: the area is read only.
- **A timer reads as a strange number**: the PLC counts it in BCD. Give the point `type` `bcd16`.
- **A write is refused**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range).
- **`overruns` keeps counting**: reads take longer than the interval. Raise `interval_ms`, move slow points to a slower group, or let reads cover gaps with `max_gap`.
