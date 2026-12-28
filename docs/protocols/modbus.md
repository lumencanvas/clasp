---
title: Modbus Gateway
description: Read and write Modbus TCP and RTU devices as CLASP params
order: 13
---

# Modbus Gateway

Read a Modbus device's registers and coils as CLASP params, and write the ones you allow. It speaks Modbus TCP, RTU frames over TCP for serial gateways, and Modbus RTU on a serial port. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to Modbus.

## Quick Start

Put the points in a file:

```json
[
  { "name": "count", "source": "40001" },
  { "name": "temp", "source": "40002", "type": "float32", "unit": "C" },
  { "name": "setpoint", "source": "40011", "access": "readwrite", "range": [0, 1500] }
]
```

Then start the gateway, with the device's address and the file:

```bash
clasp bridge -b modbus -a 10.0.0.5 -o namespace=/plant/press1 -o points=@points.json
```

`/plant/press1/count`, `/plant/press1/temp` and `/plant/press1/setpoint` appear on the router, and `/plant/press1/_status` says whether the device answers. The gateway only reads until it is given `-o writes=true`.

To try it without a device, run the simulator from the repository; it listens on port 5020:

```bash
cargo run -p clasp-industrial --example modbus_sim
clasp bridge -b modbus -a 127.0.0.1:5020 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Modbus TCP**), or in its bridges file:

```json
{ "id": "press1", "protocol": "modbus", "addr": "10.0.0.5", "options": { "namespace": "/plant/press1", "interval_ms": 500, "points": [ { "name": "count", "source": "40001" } ] } }
```

## Sources

A source names a table and an address in one of two spellings:

| Table | Modicon number (from 1) | Table and address (from 0) | Holds |
|---|---|---|---|
| Coils | `00001` to `09999` | `coil:0`, `co:0`, `c:0`, `0x:0` | bits, read and write |
| Discrete inputs | `10001` to `19999` | `di:0`, `discrete:0`, `1x:0` | bits, read only |
| Input registers | `30001` to `39999` | `ir:0`, `input-register:0`, `3x:0` | 16-bit words, read only |
| Holding registers | `40001` to `49999` | `hr:0`, `holding:0`, `4x:0` | 16-bit words, read and write |

- Six-digit Modicon numbers reach the whole table: `400001` to `465536`.
- The address after a colon may be hex: `hr:0x10`.
- `40001.3` or `hr:0.3` is bit 3 of a register, 0 to 15. Writing one changes only that bit (function 22, mask write).
- `40001@2` reads unit 2 instead of the gateway's `unit`, for a TCP gateway with several serial devices behind it. A unit behind it that does not answer marks only its own points bad; the connection is made again only after three timeouts in a row with no answer from any unit.

Device manuals differ on whether register 40001 is address 0 or 1. If every value looks shifted by one register, try the source one lower or higher.

A value wider than one register spans the registers after its source: a `float32` at `40002` takes 40002 and 40003. Many PLCs put the low word first; if a float reads as nonsense, try `"order": "CDAB"`.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/modbus` | Where the points live |
| `unit` | 1 | The unit (slave) id, 0 to 255 |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the device |
| `timeout_ms` | 1000 | How long to wait for an answer, 10 to 60000 |
| `write_multiple` | false | Write a single register with function 16 instead of 6, for devices that only take 16 |
| `framing` | `tcp` | `rtu` sends RTU frames over TCP, for a serial-to-Ethernet converter that passes frames through |
| `max_gap` | 0 | Unread registers allowed inside one read |
| `max_block` | the protocol's limit | The most registers or bits one read takes |

The address is `host` or `host:port`; the port is 502 if left out.

One read takes at most 125 input registers, 123 holding registers (the most a write of several can carry, so a block is the same both ways), or 2000 coils or discrete inputs.

## Modbus RTU

`modbus-rtu` talks to devices on a serial line through a USB to RS-485 adapter. The address is the serial port:

```bash
clasp bridge -b modbus-rtu -a /dev/ttyUSB0 -o baud=9600 -o parity=none -o unit=3 -o points=@points.json
```

| Option | Default | Meaning |
|---|---|---|
| `baud` | 19200 | Bits per second |
| `parity` | `even` | `even`, `odd` or `none` |
| `data_bits` | 8 | 7 or 8 |
| `stop_bits` | 1 | 1 or 2 |

The other options are as above, without `framing`. On the console's Bridges page, **Modbus RTU (serial)** lists the serial ports on the relay's machine, USB ones first.

Several devices share one line: run one gateway for the line and give points on other devices `@unit`, such as `40001@4`. A device that does not answer marks only its own points bad, and the line stays open.

## When Something Is Wrong

- **`_status` says `down`**: the gateway cannot reach the device. Over TCP, check the address and that nothing else holds the device's only connection (many small PLCs take one or two). The gateway tries again by itself.
- **A point is bad and `_quality/<point>` says the device refused it**: the device has no such register, or does not allow that table. Check the source against the device's register map, and the off-by-one note above.
- **Values are far off**: check `type`, `order` and `scale`. A `uint16` that should be negative is an `int16`; a float of huge or tiny numbers usually wants `CDAB`.
- **A write is refused**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range).
- **`overruns` keeps counting**: reads take longer than the interval. Raise `interval_ms`, move slow points to a slower group, or let reads cover gaps with `max_gap`.
