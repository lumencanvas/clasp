---
title: CANopen Gateway
description: Read and write the objects of CANopen nodes (I/O modules, drives, encoders, sensors) as CLASP params, with SDO, PDOs, heartbeats, emergencies and EDS files, through an slcan adapter or SocketCAN
order: 26
---

# CANopen Gateway

Read and write CANopen nodes as CLASP params. CANopen (CiA 301) runs on a CAN bus in machines, packaging and lab equipment, mobile machinery, lifts and medical devices: I/O modules, servo drives, encoders, inclinometers and sensors, up to 127 nodes. The gateway is the network's SDO client. It reads each object of a node's dictionary with SDO, takes what the nodes send by themselves in their PDOs, knows each node's state from its heartbeat, and passes on their emergency messages. It reaches the bus through the same adapters as the [CAN gateway](can.md): an slcan adapter on a serial port, one behind a TCP serial server, or a SocketCAN interface on Linux. How points, status, quality and poll groups work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md). This page covers what CANopen adds.

## Quick Start

With a CANable adapter on `/dev/ttyACM0`, on a network at 125 kbit/s, and an I/O module at node 5:

```bash
clasp bridge -b canopen -a /dev/ttyACM0 -o namespace=/line \
  -o 'points=[{"name":"inputs","source":"5 6000.1"},{"name":"temp","source":"5 6401.1","type":"int16","scale":{"gain":0.1}},{"name":"state","source":"5 state"}]'
```

`/line/inputs` is the module's first eight digital inputs, `/line/temp` its first analog input in tenths, and `/line/state` its NMT state. Give the node's EDS file, the one its maker publishes, and its objects can be named instead, with their types:

```bash
clasp bridge -b canopen -a /dev/ttyACM0 -o eds=@io-module.eds \
  -o 'points=[{"name":"inputs","source":"5 Read input 8 bit Input 1"}]'
```

To find the nodes first, look through the network. The top lists every node that answers, with its name and device profile; a node lists its state, its identity, and its objects (every one, with its EDS file; without one, those its PDOs carry):

```bash
clasp bridge -b canopen -a /dev/ttyACM0 --browse
clasp bridge -b canopen -a /dev/ttyACM0 -o eds=@io-module.eds --browse 5
clasp bridge -b canopen -a /dev/ttyACM0 -o eds=@io-module.eds --browse 5 --as-csv > points.csv
```

To try it without a network, run the simulated one that comes with the crate. It has an I/O module at node 5 and a drive at node 6, behind an slcan adapter on a TCP port:

```bash
cargo run -p clasp-industrial --example canopen_sim --features can -- --eds > io.eds
cargo run -p clasp-industrial --example canopen_sim --features can
clasp bridge -b canopen -a tcp://127.0.0.1:4004 -o start=true -o sync_ms=100 -o eds=@io.eds \
  -o 'points=[{"name":"inputs","source":"5 Inputs 1 to 8"},{"name":"position","source":"6 6064","type":"int32"}]'
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **CANopen nodes**). There, **Browse the network** lists the nodes and their objects to pick from. In the Bridge app, go to **PLC or industrial gear**, then **CANopen network**.

## Sources

A source is the node (1 to 127), then what to read of it.

| Source | Meaning |
|---|---|
| `5 6041` | Object 0x6041 of node 5, subindex 0. Indexes are hex, as CANopen writes them, with or without `0x` |
| `5 6000.1`, `5 6000:1` | Subindex 1 of object 0x6000 (the subindex in decimal, or `0x1A`) |
| `5 6000sub1A` | Subindex 0x1A, as an EDS file names its sections |
| `5 Statusword` | With an EDS file, an object by its name; a subindex by its own name, or with its object's in front (`5 Read input 8 bit Input 1`). Case and punctuation do not matter. A name two objects share is refused: give the index |
| `5 6064 sdo` | Read it with SDO even when a PDO carries it |
| `5 state` | The node's NMT state, from its heartbeat: `operational`, `pre-operational`, `stopped` |
| `5 emcy` | The node's last emergency message, as a map: `code`, `register`, `data` (the maker's five bytes, hex), `text` (what the code's class means) and `active` (false when the node says its errors are gone) |

A value's type is the point's `type`, else the EDS file's, else the object is read as an unsigned number as long as the node sends it: give a type for a signed or real object when there is no EDS file. A `string` is as long as the node sends it.

## SDO and PDOs

Objects are read with SDO, expedited or segmented as their size needs, every `interval_ms`. Before a node's points, the gateway reads which TPDOs the node sends and what each carries (objects 1800 to 1807 and 1A00 to 1A07). An object a PDO carries is taken from the PDO as the node sends it, and is not read with SDO while the PDO keeps coming. When it has not come since the last poll (the node is not operational, or sends the PDO only on change), the object is read with SDO, so a point always has the node's value. A node that boots is read again, since its mappings may be back to its defaults. `pdo: false` reads every object with SDO.

A node sends its PDOs only when it is operational. Many nodes start themselves; others wait in pre-operational for the network's NMT master. With `start`, the gateway is that master for the nodes its points name: it starts them when it connects and whenever one boots. Leave it off when a PLC or another master runs the network. A node whose PDOs are synchronous sends them on SYNC: `sync_ms` has the gateway send SYNC that often, between its SDO transfers. Leave it off when something else on the network sends SYNC.

The gateway uses each node's default SDO channel (0x600 and 0x580 plus the node). If a PLC or a configuration tool also reads the nodes over SDO at the same time, the two clients' transfers can collide: run one at a time.

## Writes

With `writes: true`, a value sent to a readwrite object goes to its node as an SDO download, expedited for four bytes or fewer, segmented for more. The node's answer is the write's: a node that refuses says why, as "the object is read only (abort 0x06010002)", and the write is refused with it. A point with no type and no EDS file is written at the size it was last read at, so read it once first, or give it a type. With an EDS file, a readwrite point on an object the file says is read only is refused before anything connects.

A value sent to a node's `state` is an NMT command: `operational` (or `start`), `stopped`, `pre-operational`, `reset` or `reset communication`.

## Quality

A reading is bad, with no value, when:

- the node does not answer ("node 9 does not answer"), or answers that it is stopped ("node 5 is stopped, and a stopped node does not answer SDO"); its other points in the poll are bad too, without waiting for each;
- the node aborts the read, with its reason: "the object does not exist (abort 0x06020000)", "the subindex does not exist";
- the value is shorter than its type;
- for `state`, the node's heartbeat has stopped for three of its periods ("node 5 has sent no heartbeat for 600 ms"), or the node sends none: its object 1017, the producer heartbeat time, is 0. Set it, with the node's tool or as a write to `5 1017`, to have its state.

## Options

| Option | Default | Meaning |
|---|---|---|
| `eds` | | The nodes' EDS file's text (`-o eds=@file.eds` reads it from a file), for every node; or an object of them by node, `{"5": "...", "6": "...", "*": "..."}` |
| `interval_ms` | 1000 | How often objects are read with SDO |
| `start` | false | Start the nodes the points name, at the start and when one boots |
| `sync_ms` | off | Send SYNC this often |
| `pdo` | true | Take objects a PDO carries from the PDO |
| `bitrate` | 125000 | The network's bit rate, which an slcan adapter is set to. SocketCAN's is set with `ip link` |
| `sdo_timeout_ms` | 500 | How long a node may take to answer an SDO request |
| `serial_baud` | 115200 | The serial port's speed, for adapters that are not USB |
| `timeout_ms` | 2000 | How long to wait for the adapter |

## When Something Is Wrong

- **No node answers**: the bit rate is not the network's (CANopen devices commonly ship at 125 kbit/s; others at 250, 500 or 1000), the bus has no termination (120 ohms at each end), or the nodes are not powered.
- **A point is bad, "does not exist"**: the node has no such object or subindex. Browse the node, or check its EDS file.
- **A value is far too big**: it is signed or real, read as unsigned for want of a type. Give the point a type, or the EDS file.
- **PDO values do not change**: the node is not operational (see its `state`): turn on `start`, or start it from the network's master. A synchronous PDO also needs SYNC.
- **Transfers fail now and then while a PLC runs**: two SDO clients are using the node's channel. Read through one of them.

What is not done yet: receive PDOs (writing outputs by PDO rather than SDO), configuring PDO mappings, block SDO transfers, node guarding, LSS (setting node ids and bit rates), CANopen FD and the gateway as a node itself.
