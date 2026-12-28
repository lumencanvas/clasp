---
title: OPC UA PubSub Gateway
description: Subscribe to OPC UA PubSub data sets, UADP over UDP multicast or UADP and JSON on an MQTT broker, every field learned from the publisher's metadata
order: 22
---

# OPC UA PubSub Gateway

Bring in the data sets that OPC UA PubSub publishers send. PubSub (OPC UA Part 14) is how PLCs, drives, edge gateways and controllers built on open62541, the .NET stack and others publish values without a session. They send them to a UDP multicast group as UADP (the binary encoding), or put them on an MQTT broker as UADP or JSON. Many subscribers can listen to one publisher. The gateway takes every data set it hears with no list of points. It names and types each field from the publisher's metadata, and keeps the quality and timestamps each one comes with. PubSub is read only here. Status and quality work as for the other gateways; see [Industrial Gateways](industrial.md).

For OPC UA's client and server model (sessions, browsing an address space, writes), see the [OPC UA Gateway](opcua.md) and the [OPC UA server](opcua.md#serving-the-router).

The messages come from the [`opcua-pubsub`](https://crates.io/crates/opcua-pubsub) crate, a Rust library of its own that encodes and decodes UADP and JSON for any program.

## Quick Start

Give the gateway the multicast group the publishers send to:

```bash
clasp bridge -b opcua-pubsub -a opc.udp://239.0.0.1:4840 -o namespace=/plant
```

Each field appears at `<namespace>/<publisher>/<data set>/<field>`: `/plant/2234/Boiler/Temperature`, `/plant/2234/Boiler/Counter`. `/plant/_status` says how many publishers and data sets were heard, how many messages came, and how many were lost or late. An ANNOUNCE lists every field with its type, unit and description.

To see what is being published before running a bridge, listen for a while (5 s unless `browse_ms` says otherwise):

```bash
clasp bridge -b opcua-pubsub -a opc.udp://239.0.0.1:4840 --browse
clasp bridge -b opcua-pubsub -a opc.udp://239.0.0.1:4840 --browse 2234/Boiler
```

The top level lists the publishers, then a publisher's data sets, then a data set's fields with their values now.

To try it without a PLC, run the publisher example from the repository. It sends a counter, a temperature, a run flag and a name, and announces its metadata every five seconds. A multicast group is sent to with a TTL of 0, so it stays on this machine.

```bash
cargo run -p opcua-pubsub --example publish -- 239.0.0.1:4840
clasp bridge -b opcua-pubsub -a opc.udp://239.0.0.1:4840
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **OPC UA PubSub**), where **Listen for publishers** shows what is heard before you save. Or add it in the relay's bridges file:

```json
{ "id": "line2", "protocol": "opcua-pubsub", "addr": "opc.udp://239.0.0.1:4840", "options": { "namespace": "/line2" } }
```

## Where It Listens

| Address | What it does |
|---|---|
| `opc.udp://239.0.0.1:4840` | Joins the multicast group on every IPv4 network this machine has, and on those that come up later; or only on the one `interface` names by its address |
| `opc.udp://0.0.0.0:4840` | Takes the datagrams sent to this machine on that port, from any network |
| `opc.udp://10.0.0.5:4840` | The same, on one of this machine's own addresses |
| `mqtt://broker` or `mqtts://broker` | Subscribes on the broker to `topics`, `opcua/#` unless told; port 1883, or 8883 for TLS |

The address may also be written `udp://` or bare as `host:port`, and the port is 4840 when left out. A publisher's WriterGroup settings say where it sends: its transport URL, such as `opc.udp://239.0.0.1:4840`.

On UDP the firewall must let datagrams in on the port, and multicast must reach this machine. Switches with IGMP snooping pass a group only to the ports that joined it, which the gateway does. A metadata request goes to the group on the network its writer was heard on. On a broker, the gateway takes the publisher from the message, or else from the topic as Part 14 lays it out: `opcua/json/data/<publisher>/<group>/<writer>`.

## Metadata

A data set's metadata names its fields, gives their types and units, and says how the data set is versioned. Without it, the fields of a Variant or DataValue message come by number (`field0`, `field1`), and RawData, which carries no types, cannot be read at all. The gateway gets metadata three ways:

- **Asked for, over UDP.** When a writer it does not know is heard, the gateway asks the publisher for its metadata. The question goes to the group, or, for unicast, to the address the message came from. Its values wait up to two seconds for the answer, asked again while they wait in case a datagram is lost, so fields arrive by name rather than by number first. A writer still unnamed after that is asked every ten seconds, and its fields take their names when the answer comes. Turn this off with `discovery=false`.
- **Announced.** Publishers send their metadata now and then, and on the broker as `ua-metadata` messages. The latest heard is the one used, so a data set the publisher changes is read the new way.
- **Given.** For a publisher that sends none, give it under `datasets`:

```json
"datasets": [
  { "publisher": 7, "writer": 1, "name": "Press",
    "fields": [ { "name": "Force", "type": "Float", "unit": "kN" }, "Count", { "name": "Mode", "type": "String" } ] }
]
```

A field is a name, or an object with `name`, `type` (an OPC UA built-in type: Boolean, Int16, UInt32, Float, Double, String, DateTime, ByteString and the rest), `unit`, `max_length` for a fixed-length RawData string, and `dimensions` for a fixed array. Fields are given in the order the publisher sends them. RawData needs a type for every field.

A browse that hears only RawData whose metadata has not come says so. Give the metadata, or browse longer with `browse_ms` until the publisher announces it.

## Addresses and Values

A field is `<namespace>/<publisher>/<data set>/<field>`. The publisher is its id (a number, or text). The data set is its metadata's name, else its writer's name (JSON), else its writer id. A field is its name, or `field<n>` when nothing names it. Characters other than letters, digits, `_`, `-` and `.` become `_`. If two data sets of a publisher would take one name, the second goes by its writer id.

| OPC UA type | Value |
|---|---|
| Boolean | `bool` |
| SByte to Int64, Byte to UInt32 | `i64` (a UInt64 past i64 as `f64`) |
| Float, Double | `f64` |
| String, LocalizedText, QualifiedName, NodeId, Guid, StatusCode | text |
| DateTime | text, RFC 3339 |
| ByteString, XmlElement, an ExtensionObject's body | bytes |
| An array | an array; a matrix nested by its dimensions |

**Quality.** A field whose status is bad keeps its last value. `<namespace>/_quality/<publisher>/<data set>/<field>` gives the status's name, such as `BadSensorFailure`, and the field counts in `_status.bad`. An uncertain one is published and named in `_status.doubtful`. A field with no status of its own takes its data set message's status. A data set message marked not valid is skipped.

**Silence.** A data set that falls silent for three times as long as it usually takes between messages (at least a second), or for `stale_ms`, has every field marked `uncertain: nothing heard for N s` until it is heard again. Keep-alive messages count as heard.

**Order.** Sequence numbers count messages lost (`_status.lost`) and drop repeats and late ones (`_status.late`), so a value never goes back in time. Changes (delta frames) update only the fields they carry.

**Events.** An event data set goes out as a CLASP event at the data set's address, a map of its fields.

**Chunks.** A data set too large for one datagram comes in chunks, each a network message of its own. The gateway puts them back together in whatever order they come, and a piece heard twice (on two networks) counts once. A piece that does not fit its message counts in `_status.undecodable`; a message still missing pieces after 5 seconds is dropped, and counts as lost when its data set has sequence numbers. Metadata announcements can come in chunks too.

**What is not read.** Secured (signed or encrypted) messages are counted in `_status.unsupported` and not read. PubSub security needs keys from a Security Key Service, which the gateway does not fetch.

PubSub is read only. A write is refused, `_status.last_write.why` says so, and the value is put back.

## Options

| Option | Default | Meaning |
|---|---|---|
| `namespace` | `/pubsub` | Where the publishers' data sets live |
| `interface` | every one | UDP: the network to join a multicast group on, by this machine's address there |
| `topics` | `["opcua/#"]` | Broker: the topic filters subscribed to |
| `publishers` | all | The publishers taken, by id: `[2234, "edge-1"]` |
| `datasets` | none | Metadata for data sets whose publishers send none (above) |
| `discovery` | true | UDP: ask a publisher for the metadata of a writer not known |
| `stale_ms` | three times the interval | How long a data set may be silent before its fields are uncertain; 0 never |
| `browse_ms` | 5000 | How long `--browse` listens |
| `username`, `password` | none | Broker: its login |
| `client_id` | its own | Broker: the MQTT client id |
| `keep_alive` | 30 | Broker: seconds between MQTT pings |
| `tls_ca` | the system's | Broker: a CA certificate file for `mqtts://` |

## When Something Is Wrong

- **Nothing heard**: the publishers send somewhere else, or the datagrams do not reach this machine. Check the publisher's transport URL, the firewall (UDP in on the port), and for multicast that the right network is used (`interface`). A publisher on the same machine needs its multicast loopback on.
- **Fields come as `field0`, `field1`**: no metadata came. The publisher may not answer discovery requests or announce its metadata. Give it under `datasets`.
- **`_status.waiting` is not 0**: RawData is heard whose metadata has not come; nothing of it is published until it does.
- **`_status.undecodable` rises**: messages that are not UADP or JSON reach the port, or the metadata given does not match what is sent (a field missing, or the wrong type).
- **`_status.unsupported` rises**: the publisher signs or encrypts its messages. Turn security off for this WriterGroup.
- **A large data set comes only now and then, and `_status.lost` rises**: it is chunked, and a message needs every piece; one datagram lost on the way loses the message. Fewer fields per DataSetWriter, a network without loss, or the broker avoids it.
- **A write is refused**: PubSub is read only here.
