---
title: IEC 61850 GOOSE Gateway
description: Listen to the GOOSE messages IEC 61850 IEDs multicast on a substation's station bus (trips, breaker positions, measurements) as CLASP params, with quality, from the station's SCD file
order: 22
---

# IEC 61850 GOOSE Gateway

Bring the GOOSE messages of a substation into CLASP as params. GOOSE (Generic Object Oriented Substation Event) is how IEC 61850 protection relays and bay controllers tell each other about trips, breaker positions and interlocks: each IED multicasts a data set straight onto the Ethernet of the station bus, sends it again within milliseconds of a change, and then repeats it at a slowing pace, so a subscriber knows the publisher is alive. The gateway is a subscriber. Each point is one member of a data set, with its quality, and it comes as the frame arrives, with no polling. How points, status and quality work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to GOOSE. For the IED's other values, its settings and its controls over MMS, see [IEC 61850](iec61850.md).

The gateway only listens. It never publishes GOOSE: a frame on a station bus can trip a breaker, so a write to a GOOSE point is refused.

The protocol comes from the [`iec61850-kit`](https://crates.io/crates/iec61850-kit) crate, which needs Rust 1.90 to build, and the raw Ethernet from its `rawether` dependency (Linux, macOS and FreeBSD).

## Quick Start

Give the gateway the network interface the station bus reaches this machine on, and the station's SCD file, and every GOOSE data set's members are the points:

```bash
sudo clasp bridge -b iec61850-goose -a eth1 -o namespace=/station -o scl=@station.scd
```

`/station/bay1ld0/ptrc1/tr/general` is then a trip as BAY1's protection sends it, `/station/bay1ld0/xcbr1/pos/stval` its breaker's position (1 open, 2 closed), and `/station/_status` says how many frames have come and whether any stream has gone silent.

To try it without a substation, write the capture of a simulated station that comes with the crate, then play it to the gateway, which needs no privilege:

```bash
cargo run -p clasp-industrial --features iec61850-goose --example goose_capture
clasp bridge -b iec61850-goose -o capture=goose_station.pcap -o namespace=/station \
  -o scl=@crates/clasp-industrial/examples/goose_station.scd
```

The station is `crates/clasp-industrial/examples/goose_station.scd`: BAY1 sends a trip and its breaker's position on `gcbTrip`, BAY2 the bus frequency with its quality on `gcbMeas`. In the minute the capture lasts, BAY1 trips at 10 s and its breaker opens 50 ms later and closes again at 30 s; BAY2's frequency steps every 2 s, is questionable from 20 s to 26 s, and goes silent at 45 s, which makes `/station/bay2ld0/mmxu1/hz/mag/f` bad with the reason `no GOOSE from BAY2LD0/LLN0$GO$gcbMeas within its time allowed to live`. At the capture's end the gateway starts it again.

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **IEC 61850 GOOSE**), or in the Bridge app under **PLC or industrial gear**, **IEC 61850 GOOSE**.

## Listening

GOOSE is not IP: it is Ethernet frames to a multicast MAC address (`01-0C-CD-01-...`), usually on a VLAN of the station bus. The machine running the gateway needs a port on that VLAN, or a port the switch mirrors the station bus to, and reading raw Ethernet needs privilege:

- **Linux**: root, or the `CAP_NET_RAW` capability: `sudo setcap cap_net_raw+ep $(which clasp-relay)`, or `AmbientCapabilities=CAP_NET_RAW` in its systemd unit.
- **macOS**: read access to `/dev/bpf*`, which root has. Wireshark's ChmodBPF gives it to a group.

Without it the gateway says so in `_status` and the log, and tries again. The address is the interface's name (`eth1`, `enp3s0`, `en0`). When every stream's MAC address is known, from the SCL file or `streams`, the interface joins just those groups; otherwise it takes every GOOSE frame and keeps the ones for its points.

A capture file (`capture`, a path on the machine running the gateway) is played in place of an interface, at the pace it was recorded, over and over. It is how to try a configuration at a desk: record the station bus with Wireshark or tcpdump on site (`tcpdump -i eth1 -w station.pcap 'ether proto 0x88b8 or (vlan and ether proto 0x88b8)'`), and save a pcapng as pcap (`editcap -F pcap in.pcapng out.pcap`). With `capture` no address is needed.

## From the SCL File

The substation's SCD file says which IED sends which data set, on which control block, to which MAC address and APPID. Give it as `scl` (`-o scl=@station.scd`) and list no points, and the points are the members of every GOOSE data set in the file, or of one IED's with `ied`. A member is at `<node>/<object>/<attribute>` in lower case, with the logical device in front when the file has more than one (`bay1ld0/xcbr1/pos/stval`), and named the same way with `_`. A whole data object in a data set is a point for each of its attributes, or one point, a map of its parts, when it holds data objects of its own. A member that is only the quality or time of another in the same data set rides with it and is no point of its own. A unit and description come from the data object.

Each stream's MAC address, APPID and configuration revision come from the file as well. Listed points win: with `points` given, the file adds none, but still addresses the streams. The Bridge app's **Load an SCL file** puts the file's points in the points table, and the streams under More settings.

## Sources

A point's `source` names the GOOSE control block and the member's place in its data set, counted from 0:

| Source | Meaning |
|---|---|
| `BAY1LD0/LLN0$GO$gcbTrip[1]` | The second member of the data set `gcbTrip` sends |
| `BAY1LD0/LLN0$GO$gcbTrip[1]q[2]` | The same, with its quality in the third member |
| `BAY1LD0/LLN0$GO$gcbTrip[0.0]q[0.1]` | The first part of a structured first member (a whole data object), with its quality in the second part |
| `BAY1LD0/LLN0.gcbTrip[1]` | The control block by reference, the same as `$GO$` |

The control block is the logical device (the IED's name and the device's instance together, as its SCL file gives them) and the block's name in `LLN0`. Browse the network to see what is heard.

A member's value has the type the publisher sends, as for [IEC 61850](iec61850.md#sources): a `Dbpos` position is 0 intermediate, 1 off (open), 2 on (closed) and 3 bad, a quality is a whole number, a structure a map of its parts. With a quality member, invalid is a bad point; questionable, or a good value marked old data, substituted, test or another detail, is uncertain, each named in the reason.

## Streams and Quality

A GOOSE frame says how long the next one may take: its time allowed to live. A stream silent longer than that has its points bad until it is heard again. A stream not heard at all within `wait_ms` (10 s) of the gateway starting is bad too, with the reason saying what to check.

A stream's points are also bad:

- when its configuration revision (`confRev`) is not the one its stream gives (`conf_rev`, from the SCL file): the publisher's configuration has changed, so its members may have moved; and
- while its publisher says it needs commissioning (`ndsCom`).

A test set or an IED under test sends simulated GOOSE, marked as such. With `simulation` off (the default) the gateway ignores it, as an IED in service does; with it on, a simulated stream is taken in place of the real one, and its values are uncertain.

`_status` counts, beside the usual figures:

| Count | Meaning |
|---|---|
| `frames` | Frames taken for the points |
| `changes` | New states among them |
| `missed` | States a stream's numbering says were missed |
| `replays` | Frames that went back in a stream's order |
| `expiries` | Times a stream went silent past its time allowed to live |
| `refused` | Frames refused: the wrong confRev, simulated GOOSE with simulation off, a data set of the wrong size |
| `malformed` | Frames that could not be read |
| `dropped` | Frames the interface could not keep up with |

## Options

| Option | Default | Meaning |
|---|---|---|
| `scl` | | The station's SCD, or an IED's ICD or CID (`-o scl=@station.scd`); with no points listed, its GOOSE data sets' members are the points, and it addresses the streams |
| `ied` | every one | The IED to take from the file |
| `streams` | | Each stream's address: `[{"gocb": "BAY1LD0/LLN0$GO$gcbTrip", "mac": "01-0C-CD-01-00-01", "appid": "0001", "conf_rev": 1}]`. A stream not given is learned from the first frame carrying its control block's name |
| `capture` | | A pcap file to play in place of the interface |
| `simulation` | false | Take simulated GOOSE in place of the real stream |
| `wait_ms` | 10000 | How long a stream may go unheard after starting before its points are bad |
| `browse_ms` | 5000 | How long a look through the network listens |

Every point is read only: `writes` and a writable point are refused.

## Finding Streams

`--browse` listens for `browse_ms` (or reads a capture through) and lists what was heard: each control block with its APPID, MAC address, data set, member count, confRev and state number, and whether it is simulated or needs commissioning. Under a control block are its members with their values, and under a structured member its parts:

```bash
sudo clasp bridge -b iec61850-goose -a eth1 --browse
sudo clasp bridge -b iec61850-goose -a eth1 --browse 'BAY1LD0/LLN0$GO$gcbTrip'
sudo clasp bridge -b iec61850-goose -a eth1 --browse 'BAY1LD0/LLN0$GO$gcbTrip' --as-csv > trip.csv
```

## When Something Is Wrong

- **`_status` says it cannot listen, with "needs root"**: see [Listening](#listening) for the privilege it needs.
- **Every point is bad with "no GOOSE heard from ..."**: nothing reached the interface. Check that it is on the station bus's VLAN (a mirrored port has to carry it), that the control block's name is right (`--browse` shows what is heard), and that the publisher's GOOSE is enabled.
- **A stream's points are bad with "sends confRev ..."**: the IED was configured again. Load the new SCD, or set its `conf_rev`.
- **A stream is never taken, and `refused` grows**: it may be simulated GOOSE from a test set; turn `simulation` on to take it.
- **`missed` grows**: states are lost between the IED and this machine, often by a mirrored port that drops under load. `dropped` counts those lost on this machine.
- **Not yet**: publishing GOOSE (never, on purpose), sampled values (IEC 61850-9-2), and GOOSE over IP (R-GOOSE).
