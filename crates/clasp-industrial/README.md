# clasp-industrial

Industrial protocol gateways for [CLASP](https://clasp.to). A PLC, meter or
drive becomes a set of params under one namespace: each point is polled,
published when it changes, and announced with its type, unit and range, so
any CLASP app, console or bridge can read it without knowing the protocol.
The same goes for the Zigbee, Z-Wave and LoRaWAN devices that other
software puts on an MQTT broker.

Protocols in this release:

| Protocol | Feature | Talks to |
|---|---|---|
| `modbus` | `modbus` (default) | Modbus TCP, or RTU frames over TCP for serial gateways |
| `modbus-rtu` | `modbus-rtu` | Modbus RTU on a serial port |
| `opcua` | `opcua` | An OPC UA server's nodes, through subscriptions |
| `opcua-server` | `opcua-server` | The params under a namespace, served as an OPC UA server |
| `s7` | `s7` | Siemens S7-300, S7-400, S7-1200, S7-1500 and LOGO! PLCs over S7comm (PUT/GET) |
| `melsec` | `melsec` | Mitsubishi MELSEC iQ-R, iQ-F (FX5), Q and L PLCs over the MC protocol (SLMP) |
| `fins` | `fins` | Omron CS1, CJ1, CJ2, CP1, CP2, NJ and NX PLCs over FINS/UDP and FINS/TCP |
| `knx` | `knx` | A KNX bus by group address, through a KNXnet/IP interface (tunnelling, UDP or TCP) or router |
| `iec104` | `iec104` | An IEC 60870-5-104 outstation by information object address, as a controlling station |
| `iec61850` | `iec61850` | An IEC 61850 IED (protection relay, bay controller, meter) over MMS: values with quality by report or read, settings and controls |
| `iec61850-goose` | `iec61850-goose` | IEC 61850 GOOSE heard on a station bus (or played from a capture file): trips, positions and measurements with quality, read only |
| `can` | `can` | A CAN bus by DBC signal, through an slcan adapter (serial or TCP) or SocketCAN on Linux |
| `j1939` | `can` | A J1939 bus by parameter group from any node, with trouble codes (DM1, DM2), the VIN and address claims |
| `canopen` | `can` | CANopen nodes by object, with SDO, PDOs, heartbeats, emergencies and EDS files, as the network's SDO client |
| `mbus` | `mbus` | Wired M-Bus meters (heat, water, gas, electricity) by primary or secondary address, through a level converter or a TCP gateway |
| `logix` | `logix` | Allen-Bradley ControlLogix, CompactLogix, GuardLogix and Micro800 controllers' tags over EtherNet/IP |
| `ads` | `ads` | Beckhoff TwinCAT 2 and TwinCAT 3 PLCs' symbols over ADS |
| `bacnet` | `bacnet` | BACnet/IP devices' objects: building controllers, air handlers, VAV boxes, meters |
| `sparkplug` | `sparkplug` | The edge nodes on a Sparkplug B MQTT broker, as a host application |
| `sparkplug-edge` | `sparkplug` | The params under a namespace, as a Sparkplug B edge node |
| `zigbee2mqtt` | `mqtt-profiles` | The Zigbee devices and groups Zigbee2MQTT puts on a broker |
| `zwave-js-ui` | `mqtt-profiles` | The Z-Wave nodes of Z-Wave JS UI's MQTT gateway, through its API |
| `chirpstack` | `mqtt-profiles` | LoRaWAN devices' uplinks from ChirpStack's MQTT integration |
| `ttn` | `mqtt-profiles` | LoRaWAN devices' uplinks from The Things Stack (The Things Network) |
| `mtconnect` | `mtconnect` | The machine tools behind an MTConnect agent, read only |
| `opcua-pubsub` | `opcua-pubsub` | OPC UA PubSub data sets, UADP on UDP multicast or UADP and JSON on an MQTT broker, read only |

The crate needs Rust 1.89, 1.90 with `iec61850` or `iec61850-goose` and 1.95 with `bacnet` (their crates need it).

Modbus runs on [tokio-modbus](https://crates.io/crates/tokio-modbus), OPC UA
on [async-opcua](https://crates.io/crates/async-opcua) (pure Rust crypto, no
OpenSSL), S7 on [s7comm](https://crates.io/crates/s7comm), MELSEC on
[melsec](https://crates.io/crates/melsec), FINS on [fins](https://crates.io/crates/fins), Logix on
[enip](https://crates.io/crates/enip), MTConnect on [mtconnect](https://crates.io/crates/mtconnect) and PubSub on
[opcua-pubsub](https://crates.io/crates/opcua-pubsub) (all from this repository), ADS on
[ads](https://crates.io/crates/ads), BACnet on
[bacnet-client](https://crates.io/crates/bacnet-client), KNX on [knust](https://crates.io/crates/knust), IEC 104 on [iec60870](https://crates.io/crates/iec60870), IEC 61850 on [iec61850-kit](https://crates.io/crates/iec61850-kit), CAN on [can-dbc](https://crates.io/crates/can-dbc) and [socketcan](https://crates.io/crates/socketcan), Sparkplug on [srad](https://crates.io/crates/srad) over
[rumqttc](https://crates.io/crates/rumqttc), and the MQTT profiles on
rumqttc alone.

## Quick start

A gateway is a `clasp_bridge::Bridge`, built from a protocol name, the
device's address and JSON options. Hosts run it against a router like any
other bridge.

```rust
use clasp_bridge::BridgeSpec;
use serde_json::json;

let bridge = clasp_industrial::create_bridge(BridgeSpec {
    id: "press1".into(),
    protocol: "modbus".into(),
    addr: "10.0.0.5:502".into(),
    options: Some(json!({
        "namespace": "/plant/press1",
        "unit": 1,
        "interval_ms": 500,
        "points": [
            {"name": "count", "source": "40001"},
            {"name": "temp", "source": "hr:2", "type": "float32", "unit": "C"},
            {"name": "speed", "source": "40011", "type": "int32", "order": "CDAB",
             "scale": {"gain": 0.1}, "access": "readwrite", "range": [0, 3000]}
        ]
    })),
    ..Default::default()
})?;
```

`/plant/press1/count`, `/plant/press1/temp` and `/plant/press1/speed` are
then params on the router.

## Points

| Field | Meaning |
|---|---|
| `name` | Unique on the device: letters, digits, `_`, `-`, `.` |
| `source` | Where on the device, in the protocol's syntax |
| `address` | Where under the namespace (default: the name), such as `tank/level` |
| `type` | Optional for OPC UA, Logix, ADS and BACnet, which type their own values. `bool`, `int8`, `uint8`, `int16`, `uint16`, `int32`, `uint32`, `int64`, `uint64`, `float32`, `float64`, `bcd16`, `bcd32`, `string` (with `length` in bytes; for S7 the STRING's declared length). IEC names (`sint`, `usint`, `byte`, `int`, `uint`, `dint`, `udint`, `real`, `lreal`, `word`, `dword`, `lint`, `ulint`, `lword`) work too |
| `order` | `ABCD` (default, big endian), `CDAB` (words swapped), `BADC` (bytes swapped), `DCBA` (little endian); for MELSEC and FINS the default is the CPU's own layout, low word first |
| `scale` | `{"gain": 0.1, "offset": 0}` or `{"raw": [0, 27648], "eng": [0, 100]}` |
| `deadband` | Publish only changes this big: a number, or a percent of `range` like `"2%"` |
| `unit`, `range`, `description` | Announced; `range` also bounds writes |
| `access` | `read` (default), `write` or `readwrite` |
| `group` | A poll group from `groups` |
| `arm` | Seconds: a write must follow arming the point |

Points can also come as CSV in `points_csv`, with a header row naming the
columns: `name`, `source`, and any of `address`, `type`, `length`, `order`,
`gain`, `offset`, `deadband`, `unit`, `min`, `max`, `access`, `group`,
`arm`, `description`, separated by commas, semicolons or tabs.
`points_from_csv` reads the same table, and a PLC tag table exported from
TIA Portal (Name, Data Type, Logical Address, Comment, in English or
German) as points, with its S7 types by their names here, and a Studio
5000 tag export (each tag of a value, and each alias) as Logix points.

## Device options

| Option | Meaning |
|---|---|
| `namespace` | Where the points live (default `/modbus`, `/opcua`, `/s7`, `/melsec`, `/fins`, `/logix`, `/ads`, `/bacnet`, `/knx`, `/iec104`, `/iec61850`, `/goose`, `/can`, `/j1939`, `/canopen`, `/mbus`) |
| `interval_ms` | How often the default group is read (1000) |
| `groups` | More poll groups: `{"fast": 100, "slow": 10000}` |
| `writes` | Writes reach the device only when this is `true` |
| `max_gap` | Modbus, S7, MELSEC and FINS: unread registers, bytes or points allowed inside one block read (0) |
| `max_block` | Modbus, S7, MELSEC and FINS: the most registers, bytes or points one read takes |

## What else is published

- `<namespace>/_status`: `state` (`connecting`, `up`, `down`, `stopped`),
  `since`, `error`, `target`, point and bad counts, poll and write counters
  and the last write.
- `<namespace>/_quality/<point>`: why a point is bad (the device refused its
  read, or the bytes are not a value), set back to null when it is good. A
  good point costs nothing extra.
- `<namespace>/_arm/<point>`: set to true to arm a point that has `arm`.

## Writes

A write is a SET of the point's address. It reaches the device only if the
point is `write` or `readwrite`, the device has `"writes": true`, the point
was armed in time when it asks for that, and the value fits the type and
`range`. Anything else is refused: logged, counted in `_status`, and the
device's value is put back at the address, at most once a second for a
point written again and again (so two gateways with a point at the same
address cannot spin). Readable points are read back at once after a write
(OPC UA sends the new value through its subscription).

The device is the source of truth. Values a router held from before a
restart are compared with the device and corrected, never written: the
gateway says so through `Bridge::sends_held_values`, and CLASP's bridge host
keeps those values apart from new writes.

## Modbus

Sources take two spellings:

- Modicon numbers, from 1: `00001` coils, `10001` discrete inputs, `30001`
  input registers, `40001` holding registers; six digits (`400001` to
  `465536`) for the whole range.
- A table and an address from 0: `coil:0`, `di:0`, `ir:0`, `hr:0` (also
  `0x:`, `1x:`, `3x:`, `4x:`), decimal or hex (`hr:0x10`).

`40001.3` or `hr:0.3` is one bit of a register (written with function 22).
`40001@2` reads unit 2 instead of the device's, for a gateway with several
devices behind it.

Options: `unit` (1), `timeout_ms` (1000), `write_multiple` (write one
register with function 16 instead of 6), `framing` (`tcp` or `rtu` over
TCP), and for `modbus-rtu` `baud` (19200), `parity` (`even`), `data_bits`
(8) and `stop_bits` (1).

A block read the device refuses is split into one read per point for good,
so one missing register marks only its own point bad. Over TCP a timeout
drops the connection and reconnects; on a serial line it marks the points
of the unit that did not answer.

## OPC UA

The address is the server's endpoint: `opc.tcp://10.0.0.5:4840/path`, or
just `10.0.0.5` (`opc.tcp://` and port 4840 are added). A source is a node
id: `ns=2;s=Line1.Temp`, `i=2258`, `ns=3;g=...`, `ns=1;b=...`, or
`nsu=urn:plant:line1;s=Temp` to name the namespace by its URI, which stays
right when the server renumbers its namespaces.

Each poll group is one subscription at the group's interval, so the server
sends changes and nothing is polled. Values keep the server's types (a
Float stays a short decimal, a DateTime is RFC 3339 text). A status the
server calls uncertain publishes the value and puts the status name in
`_quality`; a bad one marks the point. A write goes as the node's own data
type, read when the gateway connects.

Options: `security_policy` (`None`, `Basic256Sha256`,
`Aes128Sha256RsaOaep`, `Aes256Sha256RsaPss`), `security_mode` (`Sign`, or
`SignAndEncrypt`, the default with a policy), `username` and `password`,
`pki_dir` (`pki/opcua`), `trust` and `timeout_ms` (5000).

With security on, the gateway makes its own certificate in `pki_dir` and
checks the server's as `trust` says:

- `first` (default): the first certificate seen is kept in
  `pki_dir/pinned/`, and a different one later is refused until that file is
  deleted.
- `listed`: only certificates in `pki_dir/trusted/certs/`; one not there is
  saved to `pki_dir/rejected/certs/` for you to check and move.
- `any`: every certificate, for a test bench.

Without security and without a password nothing is written to disk.

A point's `deadband` is also asked of the server, so small changes are
not sent at all.

`browse` looks through a server for points: the folders, objects and
variables under a node, each variable with its type, value, unit and range
(from EngineeringUnits and EURange) and access, its source by namespace
URI. `points_csv` writes the variables found as a points CSV.

```rust
let found = clasp_industrial::browse(&spec, Some("nsu=urn:plant;s=Line1")).await?;
print!("{}", clasp_industrial::points_csv(&found.found));
```

The library's own log is kept quiet, as what it says comes back as
statuses; a `RUST_LOG` naming `opcua` lets it speak.

`opcua-server` is the other way round: an OPC UA server whose variables are
the params under its namespace (`/plant`), for SCADA, HMIs and historians.
`/plant/line1/temp` is the variable `nsu=urn:clasp;s=/plant/line1/temp`, in
folders by its segments. Numbers are Doubles, so a type never changes under
a client; booleans, text and lists keep their types, and maps are JSON
text. A gateway's `_quality` and `_status` beside the params become their
status codes (Bad, Uncertain, UncertainLastUsableValue while the gateway is
down). With `writes` on, a client's write goes to the router as a SET.
Security is `none` or `encrypt` (Basic256Sha256 and Aes256Sha256RsaPss),
with one `username` and `password` if given; client certificates are
trusted from `pki_dir/trusted/certs` (`pki/opcua-server/<id>`) or, with
`trust_clients`, all. Its status is at
`<namespace>/_opcua-server/<id>/_status`, apart from a gateway's.

## Sparkplug B

A Sparkplug gateway has no points: it is a host application on an MQTT
broker, and every metric of every edge node and device it hears becomes a
param at `<namespace>/<group>/<node>[/<device>]/<metric>`, announced from
the birth with its type, unit, range, description and access. The address
is the broker (`host`, `host:port`, or `mqtts://host`).

```rust
let bridge = clasp_industrial::create_bridge(BridgeSpec {
    id: "plant".into(),
    protocol: "sparkplug".into(),
    addr: "10.0.0.9:1883".into(),
    options: Some(json!({ "group": "Plant1" })),
    ..Default::default()
})?;
```

A death or a lost broker marks the node's metrics `offline` in `_quality`;
a Quality property that is uncertain is noted there with the value set, and
one that is bad or stale keeps the value back. A node heard without its
birth is asked to rebirth. With `writes` on, a SET goes to the node as an
NCMD or DCMD with the birth's alias and data type; a refused write, or one
the node does not answer with data within 5 seconds, puts the value back.
`_status` adds `nodes` and `devices` online.

Options: `group` (one or a list; all when left out), `host_id`
(`clasp-<id>`), `writes` (false), `rebirth` (true), `username`, `password`,
`client_id`, `keep_alive` (30) and `tls_ca`.

`sparkplug-edge` is the other way round: an edge node whose metrics are
the params under its namespace (`/edge`), as group `group` (`CLASP`) and
node `node` (the bridge's id). Metrics are born with a type from their
values that only widens; a new param or a wider type makes the node born
again, a few together. With `writes` on, a host's commands set the params;
without, the metrics are born `readOnly`. `primary_host` waits for a host
application before the birth.

`clasp_industrial::sparkplug::mqtt` is srad's transport on rumqttc's MQTT
3.1.1 client, for brokers such as Ignition's MQTT Distributor that do not
speak MQTT 5; it serves edge nodes built with `srad-eon` as well as hosts.
`examples/sparkplug_sim.rs` is an edge node, with a broker of its own when
given `--broker`.

## MQTT profiles

Zigbee2MQTT, Z-Wave JS UI, ChirpStack and The Things Stack each put their
devices on an MQTT broker in a shape of their own. A profile reads it, so
these gateways have no points either: each device's values arrive at
`<namespace>/<device>/<point>`, announced with the types, units and ranges
the software says, and the gateway they run in is the same for all four.

```rust
let bridge = clasp_industrial::create_bridge(BridgeSpec {
    id: "house".into(),
    protocol: "zigbee2mqtt".into(),
    addr: "10.0.0.9:1883".into(),
    options: Some(json!({ "writes": true })),
    ..Default::default()
})?;
```

- `zigbee2mqtt` (`/zigbee`) reads `bridge/devices` for every device's
  exposes, and groups with the settable properties their members share. A
  button's `action` is an event. Availability marks a device offline.
  Writes go to `<base>/<device>/set` in the device's own terms (`ON` and
  `OFF`, a range, an enum's values); mains devices not heard from are
  asked for their state once. Options: `base_topic` (`zigbee2mqtt`),
  `read_on_start` (true).
- `zwave-js-ui` (`/zwave`) asks the gateway's MQTT API for its nodes
  (`getNodes`), reads values from ValueID or named topics in any payload
  type, marks dead nodes offline, and writes through `writeValue`, whose
  answer says whether the node took it. Options: `prefix` (`zwave`),
  `gateway_name` (learned from its topics).
- `chirpstack` (`/lorawan`) and `ttn` (`/ttn`) set each uplink's decoded
  fields, and under `lorawan/` the radio's view (rssi, snr, gateways,
  frame, port, payload, seen). A write of `lorawan/downlink` (bytes, hex,
  or a map of port, data or object, and confirmed) is queued as a
  downlink. Options: `application`, and `stale_minutes`, after which a
  silent device's points are uncertain.

Each takes `writes` (false), `username`, `password`, `client_id`,
`keep_alive` (30) and `tls_ca`. A write is refused, and the value put
back, when writes are off, the point is read only, the value does not fit,
or the broker, the software or the device is offline; one the device does
not answer within 10 seconds is put back too. `_status` adds `devices` and
`offline`. `examples/zigbee2mqtt_sim.rs` is a Zigbee2MQTT to try it on.
Tested so far against simulated peers only.

## MTConnect

`mtconnect` (`/mtconnect`) reads an agent's probe and brings in every data
item of its devices, at `<namespace>/<device>/<name>` (its id when it has
no name; under its components' names with `paths`). It reads the current
state, then asks for every observation since the last every
`interval_ms`, reading the current state again if it fell behind the
agent's buffer and the probe again when the agent restarts. Samples are
numbers, events text (counts and overrides numbers), data sets and
tables maps, and a condition a map of its worst `level`, `code`, `text`
and `active` count. UNAVAILABLE keeps the last value with the quality
`unavailable`. Writes are refused and put back. Options: `devices`,
`paths`, `agent` (bring in the agent's own device), `stream` (the agent
sends what changed on one request, at most every `interval_ms`, with a
heartbeat; asked as before when it does not stream), `count` (1000),
`timeout_ms` (5000). The address is a URL or `host:port` (5000), and may
name one device.

## OPC UA PubSub

`opcua-pubsub` (`/pubsub`) subscribes to the data sets publishers send:
UADP datagrams to a UDP address (`opc.udp://239.0.0.1:4840`, a multicast
group joined on every IPv4 network, or `interface` only; or one of this
host's, `0.0.0.0:4840`), or UADP and JSON on an MQTT broker (`mqtt://`,
`mqtts://`, `topics` `opcua/#`). A field is
`<namespace>/<publisher>/<data set>/<field>`, the data set by its
metadata's name (else its writer's, else its writer id). Metadata names,
types and gives units to the fields and is needed for RawData: over UDP
the gateway asks a publisher for it when it hears a writer it does not
know, and holds that writer's values up to two seconds for the answer
(`discovery`); on a broker it comes as `ua-metadata`; `datasets` gives it
for publishers that send none. A bad status keeps the last value with
the status's name as quality; an uncertain one is in doubt. A data set
silent for three times its interval (at least a second, or `stale_ms`) is
in doubt until heard again. Sequence numbers count lost and late
messages in `_status`, with `messages`, `undecodable` and `unsupported`
(secured); chunked messages are put back together; events go out as
events. `--browse` listens for
`browse_ms` (5000). Writes are refused and put back. Options:
`publishers`, `username`, `password`, `client_id`, `keep_alive`,
`tls_ca`.

## Siemens S7

Sources are S7 addresses as STEP 7 and TIA Portal write them, English or
German, with or without `%`: `DB1.DBX0.3`, `DB1.DBB2`, `DB1.DBW4`,
`DB1.DBD8`, `M0.1`, `MW10`, `IW2` (or `EW2`), `QD4` (or `AD4`), `PIW256`
(read only), `PQW256` (write only), `T5`, `C3`. The size letter and the
type agree (`W` for `int16`, `D` for `float32`, `B` for `uint8`, a bit for
`bool`); 64-bit types and strings start at a `B`. A `string` is an S7
STRING whose `length` is its declared length.

Options: `rack` (0), `slot` (1; 2 for an S7-300), `connection` (`pg`, `op`
or `basic`), or `local_tsap` and `remote_tsap` for a LOGO! (`"01.00"`),
and `timeout_ms` (3000). An S7-1200 or S7-1500 must permit PUT/GET, and
its data blocks must not use optimized access. Reads go out several to a
request, as the PDU size the PLC agreed allows.

## Mitsubishi MELSEC

Sources are devices as GX Works writes them: `D100`, `W1A` and `X1F` (hex
devices), `ZR1200`, `TN5`, `M0`, `SM400`, and `D100.F` for one bit of a
word. A bit device's point is a `bool`; a word device's an `int16` unless
typed, with 32 and 64-bit types across two or four words, low word first.
A `string` runs two characters to a word, the first in the low byte. One
bit of a word is written by reading the word and writing it back.

The address must name the port the PLC's Ethernet settings open for MC
protocol: there is no standard one. Options: `series` (`q`, `iqr` for the
iQ-R form of device access, `iqf` for an FX5's octal X and Y), `code`
(`binary` or `ascii`), `transport` (`tcp` or `udp`), `frame` (`3e` or
`4e`), `network`, `station` and `module_io` for another station, and
`timeout_ms` (3000). Reads take up to 960 words or 7168 bits a request.

## Omron FINS

Sources are addresses as CX-Programmer writes them: `D100`, `W10`, `H5`,
`A448`, `100` or `CIO100`, `E0_100` for a bank of extended memory, `E100`
for its current bank, and `T5`, `C3` for a timer's or counter's present
value (a `uint16`; `bcd16` when the PLC counts in BCD), or as a `bool` its
completion flag. `W10.03` is one bit of a word, read and written on its
own. A word's point is an `int16` unless typed, 32-bit values low word
first; a `string` runs two characters to a word, the first in the high
byte. Completion flags and auxiliary words below A448 are only read.

The address is `host` or `host:port` (9600). Options: `transport` (`udp`
or `tcp`), `node` (the PLC's FINS node: the last number of its IP address
unless given, or told over TCP), `local_node`, `network`, `unit`, and
`timeout_ms` (3000). Reads take up to 999 words a request.

## KNX

Sources are a group address and its datapoint type as ETS shows them:
`1/2/3 9.001`, `1/2/3 DPST-9-1`, `1/234` or `4660` for two level and free
addresses; a point typed `bool` may leave the type off (1.001). Values
are as ETS shows them: 1.x a bool, 5.001 percent, 5.003 degrees, whole
numbers for counts, 9.x and 14.x numbers, 16.x text, and composite types
(dates, times) their text; a point's unit defaults to its type's. The
gateway listens to the bus (it pushes, with no polling), asks for each
readable group's value once connected (`read_on_start`, `read_gap_ms`),
and publishes what it writes itself, since the bus does not echo it. An
ETS group address export, in either layout, is taken as `points_csv`.
The address is the interface, `host` or `host:port` (3671). Options:
`connection` (`tunnel`, `tcp` or `routing`; for routing the address is
this computer's interface, or empty), `individual_address`, `local_ip`,
`timeout_ms` (5000).

## IEC 104

Sources are information object addresses, `4001`, or `2/4001` under
another station's common address. The gateway is a controlling station:
it starts data transfer, asks each station for all its values (a general
interrogation) and its counters once connected, and then takes what the
station sends by itself (it pushes, with no polling). Values are typed by
the station: single and double points a bool, step positions, scaled
values, bitstrings and counters whole numbers, normalized and float
measurements numbers. A value's quality descriptor is its quality:
invalid is bad, not topical, substituted, blocked and overflow are
uncertain. A written point names its command after the address:
`5000 single`, `double`, `step`, `float`, `scaled`, `normalized` or
`bits`, and `sbo` to select before operate. The address is the station,
`host` or `host:port` (2404). Options: `common_address` (1),
`interrogate` (true), `interrogation_s`, `counter_interrogation_s`,
`timeout_ms` (10000).

## IEC 61850

Sources are object references with their functional constraint,
`IED1LD0/MMXU1.TotW.mag.f[MX]`, or the MMS names the IED lists,
`IED1LD0/MMXU1$MX$TotW$mag$f`. The IED gives each value's type: a
double point (a position) is 0 to 3, a structure a map of its parts, a
time RFC 3339 text. A status or measured value carries its data
object's quality: invalid is bad; questionable, old data, substituted,
test and the other details are uncertain. Each poll group is one read;
with `reports`, those report control blocks are enabled and
interrogated, and the points their data sets carry come by report (a
buffered block resumes after the last entry heard). Settings (`SP`,
`SG`, `SE`, `SV`, `CF`, `DC`, `BL`) are written as the type the IED
gave; a grouped one (`SG`, `SE`) is edited and confirmed in the group in
force, or in `setting_group`. A point under `CO`,
`IED1LD0/CSWI1.Pos[CO]`, is a control, operated as its `ctlModel` says,
with `originator` and `origin` (`remote` unless set), asking the IED to
check interlocking (`check`). With `logs`, log control blocks
(`IED1LD0/LLN0$LG$lcb01`), each entry the IED logs is sent as an event at
`_log/<block>` with its time, reason and values, read after the last
entry seen so what was logged meanwhile arrives after a reconnect
(`log_from` oldest sends the whole log the first time). With `files`, a
directory on the IED (`COMTRADE`), each file that appears, a disturbance
record among them, is sent as an event at `_files` and saved in `files_to`
when that is given.
With `scl`, the IED's SCL file (ICD, IID, CID or SCD), and no points,
the points are the members of the file's data sets and its controllable
objects with their states (`ied` names the IED in a file of several).
The address is the IED, `host` or `host:port` (102). Options: `reports`,
`logs`, `log_from` (`now`), `files`, `files_to`, `files_from` (`now`),
`files_every_ms` (10000), `max_file_mb` (64), `scl`, `ied`, `originator` (`clasp`), `origin`, `check` (`interlock`),
`operate_timeout_ms` (30000), `setting_group`, `timeout_ms` (5000), and
for an IED that wants them `password`, `psel`, `ssel`, `tsel`,
`ap_title` and `ae_qualifier` (taken from `scl` when not given).

## IEC 61850 GOOSE

A GOOSE subscriber (`iec61850-goose`): the address is the network
interface the station bus arrives on (`eth0`), which takes root or
`CAP_NET_RAW` (on macOS, read access to `/dev/bpf*`), or none with
`capture`, a pcap file played at its recorded pace and again at its end.
A source is a member of the data set a control block sends, by place:
`IED1LD0/LLN0$GO$gcbTrip[1]`, `[0.1]` for a part of a structured
member, and `q[2]` after it for the member holding its quality (invalid
bad, questionable uncertain). With `scl`, the station's SCD, and no
points, every GOOSE data set's members are the points, named as the file
names them (`ied` for one IED's); the file also gives each stream's MAC
address, APPID and confRev, which `streams` can give by hand
(`[{"gocb": ..., "mac": "01-0C-CD-01-00-01", "appid": "0001",
"conf_rev": 1}]`), and a stream given neither is learned from its first
frame. A stream's points are bad when it goes silent past its time
allowed to live, when it is unheard `wait_ms` (10000) after starting,
when its confRev is not the one expected, and while it needs
commissioning; simulated (test) GOOSE is ignored unless `simulation` is
on, and then uncertain. `_status` counts frames, changes, missed
states, replays, expiries, refused and malformed frames, and frames the
interface dropped. It pushes, with no polling, and never publishes
GOOSE: every point is read only. `browse` listens for `browse_ms` (5000)
and lists the streams, their members and parts.

## CAN

Sources are signals of the DBC file given as `dbc` (`EngineData.EngineSpeed`,
or `0x100.EngineSpeed`), or written out as a DBC writes them
(`0x123 8|16@1- (0.1,0)`); with a DBC file and no points, every signal
is one, at `message/signal`. Values are raw bits times factor plus
offset: one plain bit a bool, named values (`VAL_`) their name, whole
factors whole numbers, else numbers; multiplexed signals come only from
frames with their multiplexer value. The gateway listens to the bus (it
pushes, with no polling), and a message not heard for three times its
DBC cycle time makes its signals uncertain (`stale_ms`). A write sends
the message once, as last heard with the signal replaced, and publishes
it, since the bus does not echo it. The address is an slcan adapter's
serial port, `tcp://host:port` for one behind a serial server, or a
SocketCAN interface (`can0`, Linux only). Options: `bitrate` (500000),
`listen_only`, `serial_baud` (115200), `timeout_ms` (2000). Classic CAN
only; CAN FD is not yet.

## J1939

The CAN gateway, on a J1939 bus (`j1939`, 250 kbit/s unless `bitrate`
says). Messages are matched by parameter group from any source address,
or from one (`EEC1.EngineSpeed from 0`); `request` asks for a message
sent only when asked, every `request_s`. Messages longer than a frame
are put back together from the transport protocol (BAM, and RTS/CTS
between two other nodes) by listening. `DM1` and `DM2` give lamps and
`{spn, fmi, count}` trouble codes, by source address unless `from`;
`VIN` the vehicle identification number; `nodes` each node's NAME from
its address claim. Values a node sends as not available or error (all
ones, or the top byte 0xFF or 0xFE) are bad readings. Requests and
writes go from `address` (249), which the gateway does not claim.

## CANopen

CANopen nodes (`canopen`, under the `can` feature), on the CAN gateway's
adapters at 125 kbit/s unless set, with the gateway as the network's
SDO client: its own SDO (expedited and segmented), PDO, NMT, heartbeat
and emergency handling, no other dependency. A source is the node (1 to
127) and an object, `5 6041`, `5 6000.1`, or with an EDS or DCF file
(`eds`, one for every node or an object of them by node) its name,
`5 Statusword`; `5 state` is the node's NMT state, `5 emcy` its last
emergency as a map. Objects are read with SDO each poll. Before a
node's points the gateway reads its TPDO mappings, and an object a PDO
carries comes from the PDO, read with SDO only when the PDO has not come
since the last poll. A heartbeat that stops makes the state bad; a node
that boots has its mappings read again. Writes are SDO downloads, and a
write to `state` an NMT command. `start` puts the points' nodes in the
operational state, `sync_ms` sends SYNC. `browse` asks every node id
for its device type, eight at a time, then lists a node's state,
identity and objects (every one with its EDS file, else those its PDOs
carry) with their values. Try it on `examples/canopen_sim.rs`, an I/O
module and a drive behind an slcan adapter on TCP.

## M-Bus

Wired M-Bus meters (`mbus`), read only, on mbus-kit's master state
machines. The address is a level converter's serial port (8E1 at `baud`,
2400 unless set) or `tcp://host:port` for an M-Bus gateway or serial
server. A source is the meter, a primary address (1 to 250, or 254 on a
bus with one meter) or the 8-digit identification number printed on it,
then the record by the words of its quantity and what tells it apart:
`5 energy`, `12345678 volume storage 1`, `5 power maximum`, `5 energy
tariff 2`; `5 record 3` by position; `5 status` and `5 meter` as maps.
Every telegram of a meter is read at each poll (`interval_ms`, 60000).
Each quantity is converted to one unit (kWh, m³, kW, m³/h, °C, K, bar,
h), or to the point's `unit` if it is of the same quantity. A meter whose
status reports an error gives uncertain values; a record the meter flags,
invalid BCD or an unset date is bad. `browse` searches the bus by
secondary address in steps of about 20 s (`search`, then `search 412` to
go on), and lists a meter's records with their sources and values.
Options: `baud`, `slack_ms` (50, or 300 over TCP), `retries` (2). Try it
on `examples/mbus_sim.rs`, four meters behind a TCP gateway.

## Allen-Bradley Logix

Sources are tag names as Studio 5000 writes them: `Line_Speed`,
`Pump.Amps`, `Recipe[3]`, `Grid[1,2]`, `Program:MainProgram.Step`, and
`Status.3` for one bit of an integer. The controller types each tag, so
`type` is optional; a STRING is text, and so is a string type of the
program's own when the point says `string`. A whole structure or array is
not a value: name a member or an element.

Options: `slot` (0, a CompactLogix; the controller's slot behind a
ControlLogix EtherNet/IP module), or `route` (`"1,2,2,10.0.0.9,1,0"`, or
`"direct"` for a Micro800), `messaging` (`connected`, the default, which
falls back by itself, or `unconnected`) and `timeout_ms` (3000). Each poll
group is read in as few Multiple Service Packets as fit, and a write goes
in the tag's own type. `logix::browse` lists tags, programs, members and
elements. Tested so far against `enip`'s controller in memory only.
`examples/logix_sim.rs` is a CompactLogix to try it on.

## Beckhoff TwinCAT (ADS)

Sources are symbol names as TwinCAT writes them: `MAIN.fTemp`,
`GVL.aSpeeds[2]`, `MAIN.stMotor.fAmps`, or a whole array of numbers as a
list; or an index group and offset, `0x4020:10`, with a `type`. The PLC
types each symbol, so `type` is optional; STRING is Windows-1252 text and
WSTRING UTF-16.

Options: `ams_net_id` (this computer's address and `.1.1`, as the PLC's
route for it says), `target_net_id` (asked of the PLC over UDP, else its
address and `.1.1`), `ams_port` (851; 801 for TwinCAT 2), `notify` (false)
and `timeout_ms` (3000). TwinCAT takes one ADS connection from a computer,
so every gateway in a process to one PLC shares one connection. A probe
before connecting says plainly when a route, a NetId or the port is wrong.
Each poll group is one sum read with the symbol version first, and a
download looks the symbols up again; a write goes by a handle for the
symbol's name. With `notify`, the PLC sends each point when it changes, as
a device notification on the symbol's handle, looking every poll group
interval, and a poll reads only the version; a download or a new
connection adds them again.
`ads::browse` lists programs, global lists, members and elements. Tested
so far against a PLC in memory only. `examples/ads_sim.rs` is a TwinCAT 3
PLC to try it on.

## BACnet/IP

Sources are objects as building tools write them: `AV3`, `av:3`,
`analog-value:3`, `BO1`, with a property after a dot (`AI1.units`,
`AV1.priority-array[8]`), else the present value. An analog present value
is a float, a binary one a bool, a multistate one an integer from 1.

Options: `device_id` (checked when it connects), `priority` (16; writes
command a present value at it, and null relinquishes it), `cov` (subscribe
to changes of value instead of polling), `cov_lifetime_s` (300),
`status_flags` (true: a fault makes a point bad, out of service or
overridden makes it uncertain), `batch` (20 objects to a
ReadPropertyMultiple), `local_port`, `interface`, `timeout_ms` (3000) and
`retries` (1). A device without ReadPropertyMultiple is read one property
at a time. `bacnet::browse` lists objects with names, values and units.
MS/TP behind a router is not reached yet. Tested so far against a
simulated device only. `examples/bacnet_sim.rs` is an air handler to try
it on.

## Adding a protocol

A protocol whose device has memory in areas (Modbus, S7, SLMP, FINS) is a
`Memory`: it names its areas (unit, read limit, writable), places a source
in one, and moves bytes. `MemoryDriver` makes a driver of it, with block
planning, splitting a refused block, decoding and encoding shared.

A protocol whose points are typed tags (OPC UA, Logix, ADS, BACnet) is a
`Driver` itself: it gives a `Reading` (good, uncertain with why, or bad
with why) for each point of a poll group, or sends them as the device
reports changes (`pushes`), and writes one checked value. It says what a
source may be through `Sources`, so mistakes are found before anything
connects.

Either way the gateway does the rest: scaling, deadbands, status,
quality, the write checks, reconnecting, and keeping held values from
being written.

## License

MIT OR Apache-2.0
