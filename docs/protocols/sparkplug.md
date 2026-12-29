---
title: Sparkplug B Gateway
description: The edge nodes on a Sparkplug MQTT broker as CLASP params, and CLASP params as an edge node
order: 17
---

# Sparkplug B Gateway

Sparkplug B is how many plants put their data on MQTT: edge nodes (Ignition Edge, Opto 22 groov, Cirrus Link's modules, many PLC gateways) publish typed metrics to a broker, announce all of them in a birth message, and then send only what changes. The gateway is a Sparkplug host application. It listens to the broker and turns every metric of every node into a CLASP param, so there are no points to list. The other way round, the `sparkplug-edge` bridge is an edge node whose metrics are the router's params, for Ignition or another SCADA host to read and write: see [Edge Node](#edge-node).

It keeps the Sparkplug state (sequence numbers, births and deaths, asking a node to rebirth) with [srad](https://crates.io/crates/srad), and speaks MQTT 3.1.1, which every Sparkplug broker does, Ignition's MQTT Distributor among them.

## Quick Start

```bash
clasp bridge -b sparkplug -a 10.0.0.9:1883 -o group=Plant1
```

The metric `Temp` of the edge node `Line3` in the group `Plant1` is then `/sparkplug/Plant1/Line3/Temp` on the router, and `/sparkplug/_status` says whether the broker answers and how many nodes are online. The gateway only listens until it is given `-o writes=true`.

To try it without a plant, run the simulator from the repository. It brings a small MQTT broker of its own and the edge node `Plant/Line1`, with the device `Pump1`:

```bash
cargo run -p clasp-industrial --features sparkplug --example sparkplug_sim -- 127.0.0.1:1884 --broker
clasp bridge -b sparkplug -a 127.0.0.1:1884 -o writes=true
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Sparkplug B**), or in its bridges file:

```json
{ "id": "plant", "protocol": "sparkplug", "addr": "10.0.0.9:1883", "options": { "group": "Plant1" } }
```

## Addresses

| Sparkplug | Address |
|---|---|
| The metric `Temp` of the node `Plant1/Line3` | `/sparkplug/Plant1/Line3/Temp` |
| The metric `Inputs/Speed` of the device `Pump 1` on that node | `/sparkplug/Plant1/Line3/Pump_1/Inputs/Speed` |

Names keep their case. A metric's `/` folders become address segments, and characters an address segment does not take (spaces, `*` and the like) become `_`. Two names that come out the same get `_2` on the second. `bdSeq` is left out; `Node Control/Rebirth` and the node's other metrics come through like any others.

## Births, Data and Deaths

- **A birth** (NBIRTH, DBIRTH) gives every metric with its type. The gateway announces them all, with type, unit, range, description and access, and sets their values.
- **Data** (NDATA, DDATA) sets the metrics that changed. A metric marked historical, stored by the node and sent later, is not set: the param shows the value now.
- **A death** (NDEATH, DDEATH, or the node's MQTT will when it drops off) marks the node's metrics `offline` in `<namespace>/_quality/<group>/<node>/<metric>`, its devices' too. The values stay as they were. The next birth clears the marks.
- **Losing the broker** marks everything offline, and `_status` says `down` and why. The gateway tries again at once, then after a second, waiting twice as long each time up to 30 seconds.
- **Data from a node the gateway has not seen born**, because the gateway started after the node or missed a message, makes it ask the node to rebirth (a `Node Control/Rebirth` command, as the specification says), and the birth brings everything within a few seconds. With `rebirth` false it only listens, and a node's metrics appear at its next birth.
- **A node born again** while it stays online, because it was asked to or has metrics to add, brings its new metrics with it, and nothing is marked offline on the way.

The gateway publishes its own STATE as a host application, on `spBv1.0/STATE/<host_id>`, `clasp-<bridge id>` unless `host_id` says otherwise. Edge nodes set up with a primary host wait for that host's STATE before they publish; give the gateway that host id only if it is meant to be the primary host.

## Values and Types

| Sparkplug | CLASP value |
|---|---|
| Int8 to Int64, UInt8 to UInt32 | integer |
| UInt64 | integer, or a float past 2^63 |
| Float, Double | float (a Float as the short decimal it was sent as, 0.1 and not 0.10000000149) |
| Boolean | true or false |
| String, Text, UUID | text |
| DateTime | RFC 3339 text in UTC |
| Bytes, File | bytes |
| Arrays | a list |
| DataSet | a map of `columns` and `rows` |
| Template (an Ignition UDT) | a map of its members |

Units, ranges and descriptions come from the metric properties Ignition sends: `engUnit`, `engLow` and `engHigh`, and `Documentation` (or `Tooltip`). A metric whose `readOnly` property is true is announced read only and refuses writes.

## Quality

A metric with no Quality property is good. Ignition sends its own quality codes, and older producers 192 for good and 500 for stale; the gateway reads both. An uncertain value is set, with `uncertain (<code>)` in its `_quality`. A bad or stale value is not set, and `_quality` says `bad (<code>)` or `stale`. A null metric is not set either, and `_quality` says `null`.

## Writes

Writes are off until `writes` is true. Then a SET of a metric's address becomes an NCMD (a node's metric) or a DCMD (a device's), naming the metric by its alias when the birth gave one, otherwise by name, with the data type from the birth. The edge node decides whether to apply it and sends the new value back as data.

A write is refused, and the param put back to the metric's value, when writes are off, the metric is read only, the node is offline, or the value does not fit the type (300 for a UInt8, text for a Boolean). A write the node sends no new value for within 5 seconds is put back too: many edge nodes take no writes until they are told to. `_status` counts writes and refusals and shows the last write and why it failed.

Integers, Float, Double, Boolean, String, Text, UUID and Bytes are written. DataSet, Template, File, array and DateTime metrics are refused.

## Status

`<namespace>/_status` holds `state` (`connecting`, `up`, `down`, `stopped`), `since`, `error`, `writes`, `refused` and `last_write`, as on every gateway (see [What Else It Publishes](industrial.md#what-else-it-publishes)), and:

| Field | What it counts |
|---|---|
| `points` | Metrics the gateway knows |
| `bad` | Metrics with something in `_quality` |
| `nodes` | Edge nodes online |
| `devices` | Devices online |

## Options

The address is the broker, as for the [MQTT bridge](mqtt.md): `host`, `host:port` (port 1883), or `mqtts://host` (port 8883) for TLS.

| Option | Default | What it does |
|---|---|---|
| `namespace` | `/sparkplug` | Where the metrics go |
| `group` | every group | One Sparkplug group id, or a list of them, to listen to |
| `host_id` | `clasp-<bridge id>` | The host id the gateway's STATE goes out as |
| `writes` | false | Send writes to the nodes as commands |
| `rebirth` | true | Ask a node to rebirth when the gateway has missed something |
| `username`, `password` | none | Sign in to the broker |
| `client_id` | `clasp-<bridge id>` | The client id at the broker; two gateways on one broker need different ones |
| `keep_alive` | 30 | Seconds between keep-alives, 5 to 3600 |
| `tls_ca` | the system's roots | A PEM file of the CAs to trust, for an `mqtts://` broker |

## Edge Node

The `sparkplug-edge` bridge is a Sparkplug edge node. Every param under its namespace is one of its metrics, named by its path under the namespace, so a SCADA host on the same broker sees the router's values as one node's tags:

```bash
clasp bridge -b sparkplug-edge -a 10.0.0.9:1883 -o namespace=/lights -o group=Show -o node=Desk
```

`/lights/fixture/1/dimmer` is then the metric `fixture/1/dimmer` of the node `Show/Desk`. On a relay, pick **Sparkplug B edge node** on the console's **Bridges** page.

- **Types** come from the values: a whole number is an Int64, any other number a Double, true or false a Boolean, text a String, bytes Bytes, and a list of one of those an array of it. A map, or a list of mixed kinds, is a String holding its JSON. A metric's type only widens: a whole number metric that gets a fraction becomes a Double, and one whose value changes kind any other way becomes a String, so each metric settles after at most two rebirths.
- **Births**: the first waits for the values the router holds (up to 3 seconds). A new param, or a type that widens, makes the node born again with the others that come within half a second, at most once every 2 seconds. A host's Rebirth command is answered at once, one every 5 seconds at most.
- **Data**: each change goes out as DATA. Changes made while the broker is away go in the birth when it is back. A null is not sent as DATA; the next birth says it.
- **Writes** are off until `writes` is true, and until then every metric is born with the property `readOnly` true, which hosts such as this gateway take as not writable. With writes on, a host's command to a metric (an NCMD) sets the param, and the new value goes back as DATA. Text written to a metric that holds a map or a list is read as JSON. The node says the new value as soon as it sets it: a write the router then refuses (a lock, a rule) shows until the param next changes.
- **Primary host**: with `primary_host`, the node is not born until that host application says it is online, as Sparkplug edge nodes do for the host they report to.

`<namespace>/_sparkplug-edge/<id>/_status`, where `<id>` is the bridge's id, says whether the broker answers, with `node` (group/node), `births`, `points` (metrics), `writes`, `refused` and `last_write`. It is kept apart from `<namespace>/_status`, so an edge node can publish a gateway's namespace (a PLC's points, for Ignition) without taking the place of the gateway's status. A param with a segment that starts with `_` (a gateway's `_status` and `_quality`, a bridge's own status) is not published as a metric.

| Option | Default | What it does |
|---|---|---|
| `namespace` | `/edge` | The params published |
| `group` | `CLASP` | The Sparkplug group id |
| `node` | the bridge's id | The edge node id. Give one with `clasp bridge`, whose own id changes at each run |
| `primary_host` | none | A host application to wait for before the node is born |
| `writes` | false | Let a host's commands set the params |
| `username`, `password`, `client_id`, `keep_alive`, `tls_ca` | as for the gateway | How it reaches the broker |

Do not give an edge node the namespace of a Sparkplug gateway on the same broker, or one above it: the gateway's params would go out as metrics, come back to the gateway as a node of their own, and grow without end.

## When Something Is Wrong

- **`_status` says `down` with `Cannot reach the MQTT broker`**: check the address and that a firewall lets the port through. With `refused the user name or password`, check `username` and `password`.
- **`up`, but no metrics**: `group` may not match the nodes' group (names are case sensitive). With `rebirth` false, nodes appear only when they next send a birth. Edge nodes set up to wait for a primary host send nothing until that host is online.
- **Metrics marked `offline`**: the node sent its death, or dropped off and the broker sent its will. They come back at its next birth.
- **A write that comes back after 5 seconds**: the edge node did not apply it. Many edge nodes take no writes until writes are turned on for the metric or the node.
- **Anything else**: the gateway's log names each write and refusal, and srad logs when it asks a node to rebirth and why.
