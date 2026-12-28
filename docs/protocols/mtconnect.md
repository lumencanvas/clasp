---
title: MTConnect Gateway
description: Bring the machine tools behind an MTConnect agent into CLASP, every data item learned from the agent's probe
order: 21
---

# MTConnect Gateway

Read every machine tool behind an MTConnect agent as CLASP params: axis positions, spindle speeds, execution state, programs, part counts and alarms. MTConnect is the open standard CNC builders (Mazak, Okuma, DMG MORI, Haas through adapters, and others) use to say what a machine is doing, and it is read only. The gateway asks the agent for its device model and brings in every data item with no list of points, then follows each change. Status and quality work as for the other gateways; see [Industrial Gateways](industrial.md).

The protocol itself comes from the [`mtconnect`](https://crates.io/crates/mtconnect) crate, a Rust library of its own that any program can use.

## Quick Start

Give the gateway the agent's address:

```bash
clasp bridge -b mtconnect -a http://10.0.0.20:5000 -o namespace=/shop
```

Each machine appears under its name: `/shop/VMC-3Axis/Xact`, `/shop/VMC-3Axis/execution`, `/shop/VMC-3Axis/system`, and `/shop/_status` says whether the agent answers and how many data items it brought in. An ANNOUNCE lists every data item with its type, unit and where it sits in the machine.

To try it without a machine, run the agent in memory from the repository: a milling machine whose X axis moves, spindle starts and stops, part count goes up and spindle condition faults now and then.

```bash
cargo run -p mtconnect --features server --example agent -- 127.0.0.1:5000
clasp bridge -b mtconnect -a 127.0.0.1:5000
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **MTConnect**), or in its bridges file:

```json
{ "id": "shop", "protocol": "mtconnect", "addr": "http://10.0.0.20:5000", "options": { "namespace": "/shop", "devices": ["VMC-3Axis"] } }
```

## The Agent

An MTConnect agent is an HTTP server, usually on port 5000: the machine builder's own, or the [MTConnect reference agent](https://github.com/mtconnect/cppagent) in front of an adapter for the machine's controller. If a browser shows XML at `http://<agent>:5000/probe`, the gateway can read it. The address may name one device, `http://10.0.0.20:5000/VMC-3Axis`, to read only that one.

## Addresses and Values

A data item is `<namespace>/<device>/<name>`: its name, or its id when it has none (many data items have only an id). A second data item of the same name goes by its id. With `-o paths=true` each data item sits under its components' names, `/shop/VMC-3Axis/base/X/Xact`, as the probe nests them. Characters other than letters, digits, `_`, `-` and `.` become `_`.

| Data item | Value |
|---|---|
| A sample (position, speed, load, temperature) | A number (`f64`); a 3D one (`PATH_POSITION`, `ORIENTATION`) or a time series an array |
| An event (availability, execution, program, mode) | Text, such as `ACTIVE`; a part count, line number or override a number |
| A data set or table | A map, by key; a table's cells as `key.cell` |
| A condition | A map: `level` (`NORMAL`, `WARNING`, `FAULT` or `UNAVAILABLE`), the worst one's `code` and `text`, and how many are `active` |

A condition keeps every warning and fault the controller has raised until it clears each one, so `level` is the worst of them and `active` says how many there are.

When the agent says a data item is `UNAVAILABLE` (the machine is off, or its adapter is not connected), the param keeps its last value and `<namespace>/_quality/<device>/<name>` says `unavailable`. A data item never reported yet is null. MTConnect is read only: a write is refused, `_status.last_write.why` says so, and the value is put back.

## Options

| Option | Default | Meaning |
|---|---|---|
| `namespace` | `/mtconnect` | Where the machines live |
| `interval_ms` | 1000 | How often the agent is asked what changed (100 or more); streamed, the most often it sends |
| `stream` | false | Have the agent send what changed as it changes, on one request, instead of being asked every interval |
| `devices` | all | The devices brought in, by name: `"VMC-3Axis"` or a list |
| `paths` | false | Put each data item under its components' names |
| `agent` | false | Bring in the agent's own device too, which reports on its adapters |
| `count` | 1000 | The most observations one ask takes; when there are more, the gateway asks again at once |
| `timeout_ms` | 5000 | How long to wait for the agent |

The gateway reads the agent's current state once, then every `interval_ms` asks for every observation since the last one, so a value that changes and changes back between two asks still comes through. If the gateway falls so far behind that the agent no longer holds what it missed, it reads the current state again. When the agent restarts, it reads the probe again, so machines added or changed come in.

With `stream`, the gateway asks once and the agent keeps the request open, sending what changed as it changes, at most every `interval_ms`, and an empty document every 10 seconds when nothing does. That is one request instead of one every interval, and a change comes as soon as the agent next looks. An agent that sends nothing for 10 seconds and `timeout_ms` together is taken as gone. An agent that answers with one document instead of a stream (or a proxy that holds the stream back) is asked every interval as before, with a line in the log saying so. An overrun or a restart is handled as when asking, and the stream starts again from there.

## When Something Is Wrong

- **`_status` says `down`: cannot connect**: nothing answers at the address. Check the agent's address and port (5000 unless set), and that a browser shows `/probe` from the same machine.
- **`_status` says `down`: HTTP 404, or NO_DEVICE**: the address names a device the agent does not have, or a path that is not an agent. Leave the device off the address and use `devices`.
- **No machines, only `_status`**: `devices` names a device the agent does not have, or only the agent's own device is there (bring it in with `agent`).
- **Every value is null or `unavailable`**: the agent runs, but its adapter is not connected to the machine, or the machine is off. The agent's own device (with `agent`) shows its adapters' connection status.
- **A write is refused**: MTConnect is read only.
- **With `stream` on, the log says "the agent does not stream"**: the agent, or a proxy in front of it, answered the streaming request with one document. The gateway asks every interval instead; values still come through.
