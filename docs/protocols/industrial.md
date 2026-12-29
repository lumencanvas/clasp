---
title: Industrial Gateways
description: PLCs, meters and drives as CLASP params, polled, announced and written safely
order: 12
---

# Industrial Gateways

An industrial gateway turns a PLC, a meter or a drive into params under one namespace. Each point on the device is read on a schedule, sent to the router when it changes, and announced with its type, unit and range, so a dashboard, a console, a rule or a lighting desk can use it without knowing the protocol.

| Protocol | Bridge | Page |
|---|---|---|
| Modbus TCP, and RTU frames over TCP for serial gateways | `modbus` | [Modbus](modbus.md) |
| Modbus RTU on a serial port | `modbus-rtu` | [Modbus](modbus.md#modbus-rtu) |
| OPC UA, from an OPC UA server in a PLC, a SCADA system or a gateway product | `opcua` | [OPC UA](opcua.md) |
| OPC UA out: the router's params served as an OPC UA server, for SCADA, HMIs and historians | `opcua-server` | [OPC UA](opcua.md#serving-the-router) |
| Siemens S7-300, S7-400, S7-1200, S7-1500 and LOGO! PLCs, over S7comm | `s7` | [Siemens S7](s7.md) |
| Mitsubishi MELSEC iQ-R, iQ-F (FX5), Q and L PLCs, over the MC protocol (SLMP) | `melsec` | [Mitsubishi MELSEC](melsec.md) |
| Omron CS1, CJ1, CJ2, CP1, CP2, NJ and NX PLCs, over FINS/UDP or FINS/TCP | `fins` | [Omron FINS](fins.md) |
| Allen-Bradley ControlLogix, CompactLogix, GuardLogix and Micro800 controllers, over EtherNet/IP | `logix` | [Allen-Bradley Logix](logix.md) |
| Beckhoff TwinCAT 2 and TwinCAT 3 PLCs, over ADS | `ads` | [Beckhoff TwinCAT (ADS)](ads.md) |
| Building controllers, air handlers, VAV boxes and meters, over BACnet/IP | `bacnet` | [BACnet/IP](bacnet.md) |
| Lights, blinds, heating and sensors on a KNX bus, through a KNXnet/IP interface or router | `knx` | [KNX](knx.md) |
| Breakers, measurements and counters of a substation RTU or grid gateway, by IEC 60870-5-104 | `iec104` | [IEC 104](iec104.md) |
| Protection relays, bay controllers and meters, over IEC 61850 (MMS), by report or read | `iec61850` | [IEC 61850](iec61850.md) |
| Trips, breaker positions and measurements as IEDs multicast them on a station bus, by IEC 61850 GOOSE (read only) | `iec61850-goose` | [IEC 61850 GOOSE](iec61850-goose.md) |
| Signals on a CAN bus (vehicles, test benches, machines), from a DBC file | `can` | [CAN](can.md) |
| Engines, transmissions and machines on a J1939 bus (trucks, tractors, construction machines, gensets), with every node's trouble codes | `j1939` | [J1939](j1939.md) |
| I/O modules, drives, encoders and sensors on a CANopen network, by SDO and PDOs, with each node's state and emergencies | `canopen` | [CANopen](canopen.md) |
| Heat, water, gas and electricity meters on a wired M-Bus, each quantity in one unit | `mbus` | [M-Bus](mbus.md) |
| Sparkplug B, from the edge nodes on an MQTT broker (Ignition, Opto 22, PLC gateways) | `sparkplug` | [Sparkplug B](sparkplug.md) |
| Sparkplug B out: the router's params as an edge node, for Ignition or another SCADA host | `sparkplug-edge` | [Sparkplug B](sparkplug.md#edge-node) |
| Zigbee devices and groups, from Zigbee2MQTT on an MQTT broker | `zigbee2mqtt` | [Zigbee2MQTT](zigbee2mqtt.md) |
| Z-Wave nodes, from Z-Wave JS UI's MQTT gateway | `zwave-js-ui` | [Z-Wave JS UI](zwave-js-ui.md) |
| LoRaWAN devices, from ChirpStack's MQTT integration or The Things Stack | `chirpstack`, `ttn` | [LoRaWAN](lorawan.md) |
| CNC machine tools, through their MTConnect agent (read only) | `mtconnect` | [MTConnect](mtconnect.md) |
| OPC UA PubSub data sets, on UDP multicast or an MQTT broker (read only) | `opcua-pubsub` | [OPC UA PubSub](opcua-pubsub.md) |

The gateways come from the `clasp-industrial` crate. They run wherever bridges run:

- `clasp bridge -b modbus`, `-b opcua`, `-b s7`, `-b melsec`, `-b fins`, `-b logix`, `-b ads`, `-b bacnet`, `-b knx`, `-b iec104`, `-b iec61850`, `-b iec61850-goose`, `-b can`, `-b j1939`, `-b canopen`, `-b mbus`, `-b sparkplug`, `-b zigbee2mqtt`, `-b zwave-js-ui`, `-b chirpstack`, `-b ttn`, `-b mtconnect` or `-b opcua-pubsub` on any machine that reaches the device and the router.
- A relay built with the `bridges` feature, from the console's **Bridges** page or a `--bridges` file, for a relay that sits on the plant network. See [Run by the Relay](README.md#run-by-the-relay).
- From Rust, with `clasp_industrial::create_bridge`.

- The Bridge app: **Add input** or **Add output**, then **PLC or industrial gear**, or **Zigbee, Z-Wave or LoRaWAN**. See [In the Bridge App](#in-the-bridge-app).

The gateways on an MQTT broker are the exception to the points below. Sparkplug edge nodes announce their metrics themselves, Zigbee2MQTT and Z-Wave JS UI list their devices with what each reports, and a LoRaWAN server passes on each device's decoded uplinks, so every one of those becomes a param with no list to give. Their status, quality and writes work as here, with `devices` and `offline` counts in `_status`. See [Sparkplug B](sparkplug.md), [Zigbee2MQTT](zigbee2mqtt.md), [Z-Wave JS UI](zwave-js-ui.md) and [LoRaWAN](lorawan.md). So is an MTConnect agent, which describes every data item of its machines: see [MTConnect](mtconnect.md). So are OPC UA PubSub publishers, whose metadata names and types each field they send: see [OPC UA PubSub](opcua-pubsub.md).

## Points

A gateway reads only the points it is given. Each point has a name, which is its address under the namespace unless `address` says otherwise, and a source, which says where it is on the device in the protocol's own terms:

```json
{
  "namespace": "/plant/press1",
  "interval_ms": 500,
  "points": [
    { "name": "count", "source": "40001" },
    { "name": "temp", "source": "40002", "type": "float32", "unit": "C", "deadband": 0.2 },
    { "name": "level", "source": "40004", "type": "int16", "scale": { "gain": 0.1 }, "unit": "%", "range": [0, 100] },
    { "name": "door", "source": "40005.2", "description": "Guard door open" },
    { "name": "setpoint", "source": "40011", "access": "readwrite", "range": [0, 1500], "unit": "rpm" }
  ]
}
```

`/plant/press1/count`, `/plant/press1/temp` and the rest are then params on the router.

| Field | Meaning |
|---|---|
| `name` | Unique on the device: letters, digits, `_`, `-` and `.` |
| `source` | Where on the device, in the protocol's syntax |
| `address` | Where under the namespace, if not the name, such as `tank/level` |
| `type` | `bool`, `int8`, `uint8`, `int16`, `uint16`, `int32`, `uint32`, `int64`, `uint64`, `float32`, `float64`, `bcd16`, `bcd32`, or `string` with `length` in bytes (for S7, the STRING's declared length; for MELSEC and FINS, two characters to a word). The IEC names `sint`, `usint`, `byte`, `int`, `uint`, `dint`, `udint`, `real`, `lreal`, `word`, `dword`, `lint`, `ulint` and `lword` work too. Left out, a register is `uint16` (a MELSEC word device or an Omron word `int16`) and a coil or bit is `bool`; OPC UA, Logix and BACnet values come typed from the device. |
| `order` | How a value wider than one register is laid out: `ABCD` (big endian, the default), `CDAB` (words swapped, common on PLCs), `BADC` (bytes swapped) or `DCBA` (little endian). On a MELSEC or Omron PLC the default is the CPU's own layout, low word first, so leave it out there. |
| `scale` | `{"gain": 0.1, "offset": 0}`, or two points of a line: `{"raw": [0, 27648], "eng": [0, 100]}`. A scaled point is a float on the router. |
| `deadband` | Send a change only this big or bigger: a number, or a percent of `range` such as `"2%"` |
| `unit`, `range`, `description` | Announced with the point; `range` also bounds writes |
| `access` | `read` (the default), `write` or `readwrite` |
| `group` | A poll group from `groups`, read at that group's interval |
| `arm` | Seconds. A write must come within this long of arming the point (below). |

A tag list kept in a spreadsheet or exported from PLC software comes in as CSV: the `points_csv` option takes CSV text whose first row names the columns `name`, `source`, and any of `address`, `type`, `length`, `order`, `gain`, `offset`, `deadband`, `unit`, `min`, `max`, `access`, `group`, `arm` and `description`, separated by commas, semicolons or tabs. A TIA Portal tag table and a Studio 5000 tag export read as they are. `clasp bridge` reads it from a file with `-o points_csv=@points.csv`, and the console's points table pastes it in or loads the file, and downloads the points back as CSV.

## Polling

The default group is read every `interval_ms` (1000). `groups` adds more, such as `{"fast": 100, "slow": 10000}`, and a point joins one with `group`.

This section is about polled protocols such as Modbus. An OPC UA server sends changes itself, and its groups are subscriptions at those intervals; see [OPC UA](opcua.md#subscriptions-not-polling).

Points next to each other on the device are read together: one request reads a run of registers, up to the protocol's limit or `max_block`. `max_gap` lets one read cover a few registers that no point uses, which is faster on most devices; it is 0 by default because some devices refuse a read that touches an address they do not have.

When a device refuses a read of several points, the gateway reads them one at a time from then on, so a single missing register marks only its own point bad.

## What Else It Publishes

- `<namespace>/_status`: `state` (`connecting`, `up`, `down` or `stopped`), `since`, the last `error`, `target`, how many points there are, how many are `bad` (not read) and how many `uncertain` (read, but in doubt, named in `doubtful`), for a gateway that polls, poll counts (`polls`), the time a poll takes (`poll_ms`) and `overruns` (polls that took longer than their interval), how many writes went through and how many were refused, and `last_write` with its point, value, time and, when refused, why. A gateway that is sent changes or serves them (Sparkplug, OPC UA server, the MQTT profiles) leaves the poll fields out and adds counts of its own, such as `devices`. It is sent at once when the state, the error, the number of bad points, the values in doubt, the write counts or those added counts change, and otherwise with fresh counts at most every 10 seconds.
- `<namespace>/_quality/<point>`: why a point is bad, such as the device refusing its read or bytes that are not a value, or why its value is in doubt, such as an OPC UA uncertain status or a BACnet object out of service. A doubtful value is still published; a bad point keeps its last one. It is set back to null when the point reads well again. A good point costs nothing here.
- `<namespace>/_arm/<point>`: set it to `true` to arm a point that has `arm`.

While the device is down, the points keep their last values, so check `_status` before trusting them; it says `down` with the error. The gateway tries again after 1 second, then 2, 4 and so on up to 30 seconds.

## Writes

A write is a SET of a point's address. It reaches the device only when all of these hold:

1. The point is `write` or `readwrite`.
2. The device has `"writes": true`. Writes are off until it is turned on, so a gateway added only to watch a machine cannot change it.
3. The point was armed in the last `arm` seconds, if it has `arm`.
4. The value fits the point's type and `range` (after undoing `scale`).

Anything else is refused: logged, counted in `_status` with the reason, and the device's value is put back at the address, so every client sees what the device really holds. A point written again and again gets its value back at most once a second, the last when the second is over, and the log says how many were refused meanwhile. A readable point is read again at once after a write that went through.

Each gateway needs a namespace of its own. Two in one namespace would overwrite each other's `_status`, and two with a point at the same address would take each other's values as writes; a relay refuses to save the second.

The device is the source of truth. When a gateway starts or reconnects to the router, the values the router held from before are compared with the device and corrected; they are never written to it. A setpoint someone set yesterday is not sent to the machine again because the gateway restarted.

## Signals It Announces

At start the gateway announces each point to the router with its type (`f64` when scaled), unit, range, access and description, and the protocol and device. A client that asks the router which signals exist under the namespace (a QUERY) gets them back.

## In the Console

Add a gateway on the console's **Bridges** page. Its points are a table: one row a point, with a second row for the address, offset, string length, arming and description. **Paste CSV** reads a tag list (a TIA Portal tag table or a Studio 5000 tag export as it is), **Download CSV** writes one, and a point the relay's check names, such as a source the protocol cannot read, is marked in red before anything is saved. The form also says when writes are on and what they let through.

## In the Bridge App

In the Bridge app, **Add input** or **Add output**, then **PLC or industrial gear**, asks what the device is and runs it as one of these gateways in the app's bridge service. Its points are a table of name, source, type, access, range and unit, with **More** for the address, byte order, string length, scale, deadband and description. **Paste CSV** reads the same tag lists as the console, **Browse** looks through an OPC UA server, a Logix controller, a TwinCAT PLC or a BACnet device with the form's settings before anything is saved, and **Save as CSV** writes the table out.

**Zigbee, Z-Wave or LoRaWAN** asks which program runs the network (Zigbee2MQTT, Z-Wave JS UI, ChirpStack or The Things Stack) and wants only its broker and sign in: the devices are learned, and **Listen** keeps the ones wanted as jacks. Their card counts devices, and says which program is offline when it is.

Each readable point becomes an input jack and each writable one an output jack, with the point's range, so a cable scales to it. Writes are off until **Let cables write to it** is turned on, and a device opened from a patch file always has them off. The card shows the gateway's `_status`: connecting, how many points it reads, points the device refused with the reason on hover, a refused write, or that the device does not answer. See [The Bridge App](../getting-started/bridge-app.md#plcs-and-industrial-gear).
