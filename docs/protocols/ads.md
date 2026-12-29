---
title: Beckhoff TwinCAT (ADS) Gateway
description: Read and write TwinCAT 2 and TwinCAT 3 PLC symbols as CLASP params over ADS
order: 19
---

# Beckhoff TwinCAT (ADS) Gateway

Read a Beckhoff TwinCAT PLC's variables as CLASP params, and write the ones you allow. The gateway speaks ADS, Beckhoff's own protocol, on TCP port 48898, as TwinCAT 2 and TwinCAT 3 answer it on Windows and on TwinCAT/BSD. It needs no TwinCAT installation or ADS router on the gateway's computer. Points are symbols by name, as TwinCAT XAE shows them, and the PLC says each one's type. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to ADS.

The protocol comes from the [`ads`](https://crates.io/crates/ads) crate, with a layer of the gateway's own over it: one shared connection to each PLC, checks before connecting, and plain errors.

**Tested so far against the PLC in memory only.** The gateway is tested against an in-memory TwinCAT PLC in the repository, which answers as Beckhoff's ADS documentation says. It has not yet been run against a physical PLC. Try it on a PLC that is not running a process first, with `writes` off, and report what you find.

## Quick Start

Put the points in a file:

```json
[
  { "name": "temp", "source": "MAIN.fTemp", "unit": "C" },
  { "name": "run", "source": "MAIN.bRun" },
  { "name": "motor.amps", "source": "MAIN.stMotor.fAmps", "unit": "A" },
  { "name": "speed2", "source": "GVL.aSpeeds[2]" },
  { "name": "setpoint", "source": "GVL.nSetpoint", "access": "readwrite", "range": [0, 1500] }
]
```

Give the PLC a route for the gateway's computer (below), then start the gateway with the PLC's address and the file:

```bash
clasp bridge -b ads -a 10.0.0.30 -o namespace=/plant/press -o points=@points.json
```

`/plant/press/temp` and the rest appear on the router, and `/plant/press/_status` says whether the PLC answers. The gateway only reads until it is given `-o writes=true`.

To see what a PLC holds before writing points, look through it:

```bash
clasp bridge -b ads -a 10.0.0.30 --browse                  # its programs and global lists
clasp bridge -b ads -a 10.0.0.30 --browse MAIN             # a program's variables
clasp bridge -b ads -a 10.0.0.30 --browse MAIN.stMotor --as-csv > points.csv
```

To try it without a PLC, run the simulator from the repository. It is a TwinCAT 3 PLC on 127.0.0.1:48898 with the symbols above and more (its source lists them), and it answers any computer as if it had a route:

```bash
cargo run -p clasp-industrial --features ads --example ads_sim
clasp bridge -b ads -a 127.0.0.1 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Beckhoff TwinCAT (ADS)**, then **Browse the PLC** to pick symbols), or in its bridges file:

```json
{ "id": "press", "protocol": "ads", "addr": "10.0.0.30", "options": { "namespace": "/plant/press", "interval_ms": 500, "points": [ { "name": "temp", "source": "MAIN.fTemp" } ] } }
```

## Reaching the PLC

ADS names every computer by an AMS NetId, six numbers such as `10.0.0.30.1.1`, and a PLC answers only computers it has a route for. Three things have to match:

1. **A route on the PLC for the gateway's computer**: its AMS NetId and its IP address. The gateway's NetId is its IP address toward the PLC with `.1.1`, so a gateway at 10.0.0.12 is `10.0.0.12.1.1`, unless `ams_net_id` says otherwise. Add the route in TwinCAT XAE (**SYSTEM**, **Routes**, **Add Route**, on the PLC's target), from the TwinCAT icon in the PLC's tray (**Router**, **Edit Routes**), or in `StaticRoutes.xml` in the PLC's TwinCAT `Target` folder. Use a static route, over TCP/IP, with the computer's IP address rather than its name.
2. **The PLC's own AMS NetId**: the gateway asks the PLC for it over UDP port 48899, and uses the PLC's IP address with `.1.1` if it does not answer. A PLC whose NetId was changed from that, and which a firewall keeps from answering UDP, needs `target_net_id`.
3. **The runtime's AMS port**: 851 for the first TwinCAT 3 PLC project, 852 for a second, 801 for TwinCAT 2. Set `ams_port` for another.

The PLC must take TCP port 48898 from the gateway's computer, and UDP 48899 to be asked its NetId.

**A gateway on the PLC's own computer** connects to `127.0.0.1` and needs no route: TwinCAT's router there gives it an address, so leave `ams_net_id` and `target_net_id` out.

### One Connection From a Computer

TwinCAT takes one ADS connection from each computer: when a second program on the same computer connects to the PLC, TwinCAT closes the first program's connection. So:

- every ADS gateway in one bridge service, `clasp bridge` or relay shares one connection to each PLC, and every gateway to one PLC must give the same `ams_net_id` (another is refused, with that said);
- another ADS program on the same computer, such as TwinCAT XAE logged in to the PLC, a `clasp bridge --browse` run while a service gateway reads, or a second bridge service, takes the connection from the gateway. The gateway reconnects and takes it back, and its status says what happened. Run such programs from another computer, or with the gateway stopped.

## Sources

A source is a symbol's name as TwinCAT writes it, or a place in the PLC's memory:

| Source | What it is |
|---|---|
| `MAIN.fTemp` | A variable of the program MAIN |
| `GVL.nSetpoint` | A variable of the global variable list GVL |
| `MAIN.stMotor.fAmps` | A member of a structure or a function block |
| `GVL.aSpeeds[2]`, `MAIN.aGrid[1,2]` | An element of an array |
| `MAIN.aLines[2].fSpeed` | Members and elements together |
| `MAIN.aSpeeds` | A whole array of numbers, as a list |
| `0x4020:10` | Index group 0x4020 (%M memory), offset 10: needs a `type` |

Names are matched without regard to case, as TwinCAT matches them. A group and offset may be written as `0x4020`, `16#4020` or `16416`.

A point is one value: a BOOL, BYTE, WORD, DWORD, LWORD, SINT, USINT, INT, UINT, DINT, UDINT, LINT, ULINT, REAL or LREAL; an enumeration, TIME or DATE as its number; a STRING or WSTRING; or a whole array of one of the number types. A structure or function block is not a value: name a member. A point that names one is marked bad, with what to name instead.

## Types

The PLC types every symbol, so a point's `type` may be left out: a REAL comes through as a float, a DINT as an integer, a BOOL as a bool. A `type` given is used as long as the symbol is that many bytes. `order`, `bcd16` and `bcd32` belong to register devices, and an ADS point refuses them: TwinCAT keeps values little endian.

A STRING is text in Windows-1252, as TwinCAT keeps it, and a WSTRING is UTF-16. A write takes text that fits the string with its ending zero: a STRING(20) takes 20 characters.

A write goes in the symbol's own type, learned from the PLC: a REAL is written as a REAL even when the client sends an integer, and a value the type cannot hold is refused before it is sent, with the type's range (an INT refuses 70000). A whole array is written as a list of as many values.

A point given by group and offset has no symbol to say its type, so it needs one, and a string one its `length` with the ending zero.

## Finding the Symbols

- **Browse.** The console's **Browse the PLC**, the Bridge app's browser, or `clasp bridge --browse`, lists the PLC's programs and global lists, then their variables with types and values. Structures, function blocks and arrays open to members and elements, and variables picked become points (read only, until made `readwrite`). A variable the PLC marks read only shows as not writable.
- **A points CSV**, as on any gateway: `name,source` and any other columns.

Browsing reads the PLC's whole symbol table, which on a large project takes a moment.

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/ads` | Where the points live |
| `ams_net_id` | the computer's IP address with `.1.1` | The gateway's AMS NetId, as the PLC's route for it names it |
| `target_net_id` | asked of the PLC, else its IP address with `.1.1` | The PLC's AMS NetId |
| `ams_port` | 851 | The PLC runtime's AMS port: 851 for the first TwinCAT 3 PLC, 801 for TwinCAT 2 |
| `notify` | false | Have the PLC send each change as a device notification, looking every poll group interval, instead of reading the points (see [Changes as They Happen](#changes-as-they-happen)) |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the PLC |
| `timeout_ms` | 3000 | How long to wait for an answer, 100 to 60000 |

The address is `host` or `host:port`; the port is 48898 if left out. A NetId may leave out its last numbers, which are then 1: `10.0.0.30` is `10.0.0.30.1.1`.

## How It Reads

Before connecting, the gateway sends one request of its own, so that a missing route, a wrong NetId or port, or an address that is not a TwinCAT PLC at all, is said plainly instead of waited on. Then it looks up every point's symbol by name, in one request, to learn where it is and its type.

Each poll group is one sum request: every point in the group, and the PLC's symbol version with them. A download or an online change moves the version, and the gateway looks the symbols up again before using what it read, so a point never reads another variable's place. A symbol the PLC refuses is bad alone, with the reason in `_quality`, and the rest of the group comes through. A PLC without sum requests (an older TwinCAT 2) is read one request at a time.

A write to a symbol checks the symbol version first, and goes by a handle the PLC gives for the symbol's name. So a value always lands where the symbol is now, even after a download no read has seen yet.

## Changes as They Happen

With `notify` on, the gateway adds an ADS device notification for each readable point, and the PLC sends the point's value when it changes. The PLC looks for a change every poll group interval, so a point in a 100 ms group is sent within about 100 ms of changing, and a point that does not change costs nothing on the wire. Each point is read once when its notification is added, so it has a value at once.

A poll then reads only the symbol version, and the points the PLC took no notification for. A symbol's notification goes by a handle for its name, as a write does: after a download it sends nothing, rather than whatever is now where the symbol was, and the next poll sees the new version and adds the notifications again. Keep `interval_ms` short enough for that: it is how soon a download is noticed.

Notifications are added and deleted many at a time, with sum requests. A PLC without sum requests (an older TwinCAT 2) is read as before, with a line in the log saying so. A connection that closes is seen at once, not at the next poll; the new connection adds them again, and the gateway deletes those of the one that went, should the PLC still have them.

Each TwinCAT runtime numbers its own notifications, and what it sends does not say which runtime it came from. So on one connection, the first runtime to have notifications keeps them: a gateway to a second runtime on the same PLC (port 852 beside 851) reads its points instead, and says so in the log.

## When Something Is Wrong

- **"the PLC closed the connection: it has no route for this computer"**: add the route the message names, on the PLC. The NetId must be the one the gateway uses (`ams_net_id`, or its IP address with `.1.1`) and the address its IP address toward the PLC.
- **"the PLC at ... did not answer"**: the route, or `target_net_id`, does not match. Some TwinCAT versions say nothing to a computer without a route.
- **"does not speak ADS"**: something other than a TwinCAT PLC is at that address and port. The port is 48898; 48899 is UDP only.
- **"the PLC's router does not know ...: give the PLC's AMS NetId as target_net_id"**: the PLC's NetId is not its IP address with `.1.1` and it did not say its own over UDP. TwinCAT XAE shows it beside the PLC's target when choosing or adding one.
- **"the PLC has no runtime on AMS port 851"**: the PLC project is not running, or runs on another port: 852 for a second project, 801 for TwinCAT 2.
- **A point is bad: "no such symbol on the PLC"**: the name is wrong, or the variable is kept out of the PLC's symbol table, such as one marked `{attribute 'symbol' := 'none'}`.
- **"it is a ST_Motor: name one of its members, as Name.Member"**: the source names a whole structure or function block. Browse it for its members.
- **A write is refused, "the PLC does not permit reading or writing it"**: the variable is read only on the PLC, such as one marked `{attribute 'symbol' := 'read'}`.
- **"another ADS gateway here reaches ... as ...: give every gateway to it the same ams_net_id"**: two gateways in one host give one PLC different `ams_net_id`s. TwinCAT takes one connection from a computer, so they must be the same.
- **"the PLC stopped answering"**, now and then: another ADS program on this computer connected to the PLC and TwinCAT closed this one for it. See [One Connection From a Computer](#one-connection-from-a-computer).
- **Any other refused write**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range) or which type the value did not fit.
- **`overruns` keeps counting**: reads take longer than the interval. Raise `interval_ms` or move slow points to a slower group.
- **With `notify` on, the log says "its points are read"**: the PLC takes no sum requests, or another runtime on that PLC has the notifications of the connection. The points still come through, read every interval.
