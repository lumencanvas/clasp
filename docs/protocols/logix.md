---
title: Allen-Bradley Logix Gateway
description: Read and write ControlLogix, CompactLogix, GuardLogix and Micro800 tags as CLASP params
order: 16
---

# Allen-Bradley Logix Gateway

Read a Rockwell Logix controller's tags as CLASP params, and write the ones you allow. The gateway speaks EtherNet/IP and CIP on port 44818, as ControlLogix, CompactLogix, GuardLogix and Micro800 controllers answer it, with no driver, RSLinx or Rockwell software. Points are tags by name, as Studio 5000 shows them, and the controller says each one's type. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to Logix.

The protocol itself comes from the [`enip`](https://crates.io/crates/enip) crate, a Rust library of its own that any program can use.

**Tested so far against the controller in memory only.** The gateway and `enip` are written from Rockwell's published Logix data access manual (1756-PM020) and tested against the in-memory controller `enip` ships, which answers as that manual says. They have not yet been run against a physical controller. Try it on a controller that is not running a process first, with `writes` off, and report what you find.

## Quick Start

Put the points in a file:

```json
[
  { "name": "temp", "source": "Oven_Temp", "unit": "C" },
  { "name": "speed", "source": "Speed", "unit": "rpm" },
  { "name": "pump.amps", "source": "Pump.Amps", "unit": "A" },
  { "name": "step", "source": "Program:MainProgram.Step" },
  { "name": "setpoint", "source": "Setpoint", "access": "readwrite", "range": [0, 1500] }
]
```

Then start the gateway, with the controller's address and the file:

```bash
clasp bridge -b logix -a 10.0.0.20 -o namespace=/plant/line2 -o points=@points.json
```

`/plant/line2/temp` and the rest appear on the router, and `/plant/line2/_status` says whether the controller answers. The gateway only reads until it is given `-o writes=true`.

To see what a controller holds before writing points, look through it:

```bash
clasp bridge -b logix -a 10.0.0.20 --browse                   # its tags and programs
clasp bridge -b logix -a 10.0.0.20 --browse Pump              # a structure's members
clasp bridge -b logix -a 10.0.0.20 --browse Program:MainProgram --as-csv > points.csv
```

To try it without a controller, run the simulator from the repository. It is a CompactLogix on port 44818 with the tags above and more (its source lists them):

```bash
cargo run -p clasp-industrial --features logix --example logix_sim
clasp bridge -b logix -a 127.0.0.1 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Allen-Bradley Logix**, then **Browse the controller** to pick tags), or in its bridges file:

```json
{ "id": "line2", "protocol": "logix", "addr": "10.0.0.20", "options": { "namespace": "/plant/line2", "interval_ms": 500, "points": [ { "name": "temp", "source": "Oven_Temp" } ] } }
```

## Reaching the Controller

The address is the device the gateway connects to, and the slot or route says where the controller is behind it.

| Controller | Address | Options |
|---|---|---|
| CompactLogix (5370, 5380, 5480) | Its own Ethernet port | none: `slot` is 0 |
| ControlLogix or GuardLogix | An EtherNet/IP module in its chassis, such as a 1756-EN2T | `slot`: the controller's slot in that chassis |
| A controller in another chassis | A module in the first chassis | `route`, below |
| Micro820, Micro850, Micro870 | Its own Ethernet port | `route` `direct` |

A `route` is the path from the device the address names, as pairs of a port and where on it: `1,2` is the backplane (port 1), slot 2; `2,10.0.0.9` is the module's Ethernet port (port 2) to the address 10.0.0.9. So `-o route=1,2,2,10.0.0.9,1,0` goes through the module in slot 2 to the chassis at 10.0.0.9, to the controller in its slot 0. `slot=N` is the same as `route=1,N`.

## Sources

A source is a tag's name as Studio 5000 writes it:

| Source | What it is |
|---|---|
| `Oven_Temp` | A controller-scoped tag |
| `Program:MainProgram.Step` | A tag of the program MainProgram |
| `Pump.Amps` | A member of a structure (a UDT, or a TIMER's `.ACC`) |
| `Recipe[3]`, `Grid[1,2]` | An element of an array, of one, two or three dimensions |
| `Pump.History[4]`, `Lines[2].Speed` | Members and elements together |
| `Status.3` | Bit 3 of an integer tag (SINT, INT, DINT or LINT), as a `bool` |
| `Local:1:I.Data` | An I/O tag |

Names are matched without regard to case, as the controller matches them.

A point is one value: an atomic tag (BOOL, SINT, INT, DINT, LINT, USINT, UINT, UDINT, ULINT, REAL, LREAL) or a string. A whole structure or array is not a point's value: name a member or an element. A point that names one is marked bad, with what to name instead.

## Types

The controller types every tag, so a point's `type` may be left out: a REAL comes through as a float, a DINT as an integer, a BOOL as a bool. A bit is a `bool`, and takes no other type. `order`, `bcd16` and `bcd32` belong to register devices, and a Logix point refuses them.

A STRING tag is text. So is a string type of the program's own (a STRING20, made in Studio 5000 as a string of 20) when its point says `"type": "string"`. A write takes Latin-1 text, as long as the string's type holds, and keeps the type's own layout.

A write goes in the tag's own type, learned from reading it: a REAL is written as a REAL even when the client sends an integer, and a value the type cannot hold is refused before it is sent, with the type's range (an INT refuses 70000). A bit is written with a read-modify-write the controller does itself, so the integer's other bits keep what they hold, even when the program changes them meanwhile.

## Finding the Tags

There are three ways in, besides typing names:

- **Browse.** The console's **Browse the controller**, or `clasp bridge --browse`, lists the controller's tags and programs with their types and values. Structures and arrays open, to members and elements, and variables picked become points (read only, until made `readwrite`).
- **A Studio 5000 tag export.** In Logix Designer, **Tools**, **Export**, **Tags and Logic Comments** writes a CSV of the project's tags. Load it on the console's **Paste CSV**, or give it to `clasp bridge -o points_csv=@tags.csv`. Each tag of a value, and each alias, becomes a point named after it (a program's tag with the program's name in front) with its description. Structures and arrays are left out: browse the controller for their members. A tag whose External Access is None is left out too, since it cannot be read.
- **A points CSV**, as on any gateway: `name,source` and any other columns.

Browsing does not see a tag's External Access, so it shows every tag as one that can be written. A write to a tag that is Read Only is refused by the controller, and the gateway says so.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row, or a Studio 5000 tag export. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/logix` | Where the points live |
| `slot` | 0 | The controller's slot in the chassis |
| `route` | none | Instead of `slot`: the path through modules, as `1,2,2,10.0.0.9,1,0`, or `direct` for a Micro800 |
| `messaging` | `connected` | `connected` opens a CIP connection and sends requests over it; `unconnected` sends each one on its own |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the controller |
| `timeout_ms` | 3000 | How long to wait for an answer, 100 or more |

The address is `host` or `host:port`; the port is 44818 if left out.

## How It Reads

With `connected` messaging the gateway opens one CIP connection, as large as the controller takes: 4002 bytes where it takes a large one, 504 where it does not. A controller that does not take connections, or has none free, is asked without one, which is slower. `messaging` set to `unconnected` skips the connection from the start. Either way the connection is opened again after a minute with nothing to send, before the controller would close it.

Each poll group's tags go in as few requests as fit, many tags to one Multiple Service Packet. A tag the controller refuses is bad alone, with the reason in `_quality`, and the rest of the batch comes through. A value too big for one answer, such as a long string or a large member, is read in pieces. A controller that does not take batches is asked one tag at a time.

## When Something Is Wrong

- **`_status` says `down`, "nothing is at that slot or address: check the slot, or the route"**: the slot or route does not reach a controller. On a ControlLogix, the slot is the controller's, not the EtherNet/IP module's.
- **"no answer through the route"**: a module along the route did not pass the request on. Check each port and address in the route.
- **A point is bad: "no such tag: check its name, with Program:Name. before a program's tag"**: the name is wrong, or the tag is a program's and needs `Program:MainProgram.` in front.
- **"no such tag or element"**: an array index past the array's end, or a member the structure does not have.
- **"the tag is a structure: name one of its members, as Tag.Member"**: the source names a whole UDT. Browse it for its members.
- **A write is refused, "the tag's External Access does not allow it"**: in Studio 5000 the tag's External Access is Read Only or None. Make it Read/Write to write it from the gateway.
- **Any other refused write**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range) or which type the value did not fit.
- **"the controller has no connections free"**: other clients hold the controller's connections. Close some, or set `messaging` to `unconnected`.
- **`overruns` keeps counting**: reads take longer than the interval. Raise `interval_ms` or move slow points to a slower group.
