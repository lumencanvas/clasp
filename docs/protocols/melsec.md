---
title: Mitsubishi MELSEC Gateway
description: Read and write Mitsubishi MELSEC iQ-R, iQ-F (FX5), Q and L PLCs as CLASP params over the MC protocol (SLMP)
order: 15
---

# Mitsubishi MELSEC Gateway

Read a Mitsubishi PLC's devices (data registers, relays, inputs, outputs, timers and counters) as CLASP params, and write the ones you allow. The gateway speaks the MC protocol, which Mitsubishi also calls SLMP, to iQ-R, iQ-F (FX5), Q and L CPUs and their Ethernet modules, with no driver or Mitsubishi software. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to MELSEC.

The protocol itself comes from the [`melsec`](https://crates.io/crates/melsec) crate, a Rust library of its own that any program can use.

## Quick Start

Put the points in a file:

```json
[
  { "name": "temp", "source": "D100", "type": "float32", "unit": "C" },
  { "name": "speed", "source": "D110", "unit": "rpm" },
  { "name": "running", "source": "M0" },
  { "name": "setpoint", "source": "D120", "access": "readwrite", "range": [0, 1500] }
]
```

Then start the gateway, with the PLC's address, the port it opens for MC protocol, and the file:

```bash
clasp bridge -b melsec -a 192.168.3.39:5000 -o namespace=/plant/line2 -o points=@points.json
```

`/plant/line2/temp`, `/plant/line2/speed` and the rest appear on the router, and `/plant/line2/_status` says whether the PLC answers. The gateway only reads until it is given `-o writes=true`.

To try it without a PLC, run the one in memory from the repository: a counter in D0, a wave in D10 as a `float32`, and M0 on.

```bash
cargo run -p melsec --features server --example plc -- 127.0.0.1:5000
clasp bridge -b melsec -a 127.0.0.1:5000 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Mitsubishi MELSEC**), or in its bridges file:

```json
{ "id": "line2", "protocol": "melsec", "addr": "192.168.3.39:5000", "options": { "namespace": "/plant/line2", "interval_ms": 500, "points": [ { "name": "temp", "source": "D100", "type": "float32" } ] } }
```

## Setting Up the PLC

A MELSEC CPU answers MC protocol only on a port its Ethernet settings open for it. There is no standard port, so the address always has one.

| PLC | Where, in GX Works |
|---|---|
| iQ-R, iQ-F (FX5) | GX Works3: **Module Parameter**, **Ethernet Port**, **External Device Configuration**. Add an **SLMP Connection Module**, with TCP or UDP and a port number. |
| Q or L, built-in Ethernet | GX Works2: **PLC Parameter**, **Built-in Ethernet Port Setting**, **Open Setting**. Add a connection with protocol TCP or UDP, open system **MC Protocol**, and a port. |
| QJ71E71 or LJ71E71 module | GX Works2: **Network Parameter**, the module's **Open Setting**, as above. |

On the same page, **Communication Data Code** is binary or ASCII. Binary is the default for both the PLC and the gateway; if the PLC is set for ASCII, give `-o code=ascii`. A PLC set for the other code does not answer at all, so a mismatch shows as a timeout.

On a Q or L CPU, writes also need **Enable online change** (or **Permit writing in RUN**) in the built-in Ethernet settings. Write the parameters to the PLC and reset it.

An iQ-F (FX5) numbers X and Y in octal, as GX Works3 shows them: give `-o series=iqf` so `X17` means the same input there as it does in the program.

## Sources

A source is a device as GX Works writes it:

| Source | What it is |
|---|---|
| `D100`, `SD10`, `R50`, `ZR1200` | Data, special and file registers: words |
| `W1A`, `SW10` | Link and link special registers: words, numbered in hex |
| `TN5`, `STN5`, `CN3` | A timer's, retentive timer's or counter's current value: a word |
| `Z0` | An index register: a word |
| `M0`, `L10`, `F5`, `V0`, `S0`, `SM400` | Internal, latch, annunciator, edge, step and special relays: bits |
| `X1F`, `Y10`, `DX10`, `DY10` | Inputs and outputs: bits, numbered in hex (octal X and Y on an iQ-F). Inputs are only read. |
| `B1F`, `SB10` | Link and link special relays: bits, numbered in hex |
| `TS5`, `TC5`, `STS5`, `STC5`, `CS3`, `CC3` | Timer, retentive timer and counter contacts and coils: bits |
| `D100.F` | One bit of a word, 0 to F |
| `RD0` | A refresh data register, with `series` `iqr` |

A bit device's point is a `bool`. A word device's point is an `int16` unless its `type` says otherwise: `uint16`, `bcd16`, or a 32-bit `float32`, `int32`, `uint32` or `bcd32` that takes two words, or a 64-bit type that takes four. A 32-bit value is low word first, as the CPU keeps a double word or a float in D100 and D101; leave `order` out.

A `string` of `length` bytes runs over as many words as it needs, two characters to a word with the first in the low byte, as the CPU's `$MOV` keeps it, and ends at the first zero byte. A write pads the rest with zeros. Each character is one byte, so a write takes Latin-1 text only.

A bit of a word (`D100.F`) is written by reading the word and writing it back with the bit changed, since MC protocol has no write of one bit of a word; a program that writes another bit of the same word in between loses that change. Where that matters, use a bit device such as M instead.

Long timers and counters (`LTN`, `LCN`) and the long index register `LZ` are not supported yet.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/melsec` | Where the points live |
| `series` | `q` | The CPU: `q` for Q and L (and an iQ-R or iQ-F in their Q-compatible form), `iqr` for an iQ-R or iQ-L in its own form, needed for `RD` and device numbers past 16,777,215, or `iqf` for an FX5, whose X and Y are octal |
| `code` | `binary` | `binary` or `ascii`, as the port is set |
| `transport` | `tcp` | `tcp` or `udp`, as the port is opened |
| `frame` | `3e` | `3e` or `4e`. A 4E frame carries a serial number, so over UDP a late answer to an earlier request is passed over. |
| `network`, `station` | 0, 255 | Another station, reached through this one |
| `module_io` | `03FF` | The module a request goes to: `03FF` is the CPU |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the PLC |
| `timeout_ms` | 3000 | How long to wait for an answer, 100 or more. The PLC is told to give up in half of it, so its own error comes back first. |
| `max_gap` | 0 | Unread points allowed inside one read |
| `max_block` | 960 words, 7168 bits | The most points one read takes |

The gateway reads nearby points of one device in one request, up to 960 words or 7168 bits. A request the PLC refuses is split, so one bad point marks only itself bad.

## When Something Is Wrong

- **"give the port the PLC opens for MC protocol"**: the address has no port. Add the one from the PLC's Ethernet settings, such as `:5000`.
- **`_status` says `down`: no answer within the timeout**: the port is not open for MC protocol, it is opened for the other transport (TCP or UDP), or the PLC is set for the other code. Check the open setting and `code`.
- **`_status` says `down`: connection refused**: nothing listens on that port. On an iQ-R or FX5, check that the SLMP connection module is in the configuration written to the PLC.
- **A point is bad with "end code 0xC056"**: the device number is past the end of the device in this CPU, or past the end of a file register. Check the device's range in the PLC parameters.
- **"end code 0xC05B" or "0x4031"**: the CPU does not have that device, or not that many of it.
- **"end code 0xC059"**: the CPU or module does not take the command: on some Ethernet modules give `series` `q`, not `iqr`.
- **Writes are refused with an end code, and reads work**: online change (writing in RUN) is not enabled on a Q or L CPU.
- **An input on an FX5 is the wrong one**: give `series` `iqf`, so X and Y are octal.
- **A write is refused**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range). An input (X, DX) cannot be written.
- **`overruns` keeps counting**: reads take longer than the interval. Raise `interval_ms`, move slow points to a slower group, or let reads cover gaps with `max_gap`.
