---
title: Protocol Bridges
description: Bridge OSC, MIDI, MQTT, DMX, Art-Net, sACN, HTTP, WebSocket, Modbus, OPC UA, Siemens S7, Mitsubishi MELSEC, Omron FINS, Allen-Bradley Logix, Beckhoff TwinCAT (ADS), BACnet/IP, KNX, IEC 60870-5-104, IEC 61850 (MMS and GOOSE), CAN (with DBC files), J1939, CANopen, M-Bus meters, Sparkplug B, Zigbee2MQTT, Z-Wave JS UI, LoRaWAN, MTConnect and OPC UA PubSub to CLASP
order: 1
---

# Protocol Bridges

CLASP bridges external protocols to its signals. Devices speaking OSC, MIDI, MQTT, Art-Net, DMX, sACN, HTTP, WebSocket or Socket.IO can participate in the same signal routing graph without modification, and [industrial gateways](industrial.md) bring in PLCs, meters, drives and building controllers, the Zigbee, Z-Wave and LoRaWAN devices that Zigbee2MQTT, Z-Wave JS UI, ChirpStack and The Things Stack put on a broker, the machine tools behind an MTConnect agent, and the data sets OPC UA PubSub publishers send. A lighting desk sending Art-Net, a synthesizer sending MIDI, and a web dashboard using WebSocket all share the same address space and see each other's state.

## How Bridging Works

A bridge sits between an external protocol and a CLASP router. It performs two translations:

**Inbound**: the bridge listens for messages on the external protocol, translates each message into a CLASP signal (address + value + signal type), and forwards it to the router.

**Outbound**: the bridge subscribes to CLASP signals matching its namespace. When a signal arrives from the router, it translates it back into the external protocol's format and sends it to the external device.

This bidirectional translation means any CLASP client can control an OSC synthesizer, any MQTT sensor can feed data to a web dashboard, and any Art-Net lighting fixture can be driven from a Python script, all without those devices knowing CLASP exists.

## Bridges Do Not Talk to Each Other

Each bridge only talks to the router. An OSC bridge puts what it receives under `/osc`, and an Art-Net bridge sends out what is set under `/artnet`, so running both does not make a fader move a light. Something has to copy the value from one address to the other, usually scaling it on the way:

- **A rule in the relay**: needs no extra program. The relay must be built with the `rules` feature; its Docker image is, a plain `cargo build` is not.
- **A signal route in the Bridge app**: works while the app is open.
- **Your own client**: subscribes to one address and sets the other.

[TouchOSC to lights](touchosc-to-lights.md) shows the first two.

## Three Modes

Bridges run in one of three ways depending on your deployment needs.

### Standalone Bridge

A standalone bridge is a separate process that connects to a CLASP router as a client. Run one with `clasp bridge`, or add a connection in the Bridge app:

```bash
clasp bridge -b osc -a 0.0.0.0:8000 -r ws://localhost:7330
clasp bridge -b midi -a "IAC Driver Bus 1" -r ws://localhost:7330
clasp bridge -b mqtt -a localhost:1883 -r ws://localhost:7330
clasp bridge -b http -a 127.0.0.1:8080 -r ws://localhost:7330
```

For a first setup, follow [TouchOSC to lights](touchosc-to-lights.md) step by step.

See the [CLI reference](../reference/clasp-cli.md#clasp-bridge) for each protocol's address and options. (`clasp osc`, `clasp mqtt`, `clasp http` and `clasp websocket` only print what they receive; they do not connect to a router.)

Standalone bridges can run on different machines from the router, making them suitable for distributed setups where protocol devices are on separate networks.

### Embedded in Relay

MQTT and OSC bridges can run inside the relay process itself via command-line flags:

```bash
clasp-relay --mqtt-port 1883 --mqtt-namespace /mqtt
clasp-relay --osc-port 8000 --osc-namespace /osc
```

These need a relay built with the `mqtt-server` and `osc-server` features. The relay's Docker image is built with them (`--features full`); a plain `cargo build` of the relay is not, and then ignores `--mqtt-port` and `--osc-port`.

Embedded mode provides lower latency (no network hop between bridge and router) and simpler deployment (one process instead of two). Use this when the relay and the protocol devices are on the same machine or network.

### Run by the Relay

A relay built with the `bridges` feature (its `full` build and Docker image have it) runs bridges itself, for when the relay is the machine on the lighting or plant network, or holds the USB DMX interface or RS-485 adapter. Add them on the console's **Bridges** page (see [Console](../deployment/console.md#bridges)), or list them in a file:

```bash
clasp-relay --bridges bridges.json
```

```json
{
  "bridges": [
    { "id": "desk", "protocol": "osc", "addr": "0.0.0.0:9000", "output": "10.0.0.20:8000", "options": { "namespace": "/stage" } },
    { "id": "dimmers", "protocol": "dmx", "addr": "/dev/ttyUSB0", "options": { "interface": "enttec-pro", "universe": 1 } },
    { "id": "sensors", "protocol": "mqtt", "addr": "broker.local:1883", "options": { "topics": ["sensors/#"] }, "enabled": false }
  ]
}
```

Each bridge takes what `clasp bridge` takes: `addr` is `--addr` (left out, the protocol's default), `output` is `--output`, and `options` are the `-o` options. With the console on and no `--bridges`, the bridges are kept in `bridges.json` in the console's data folder.

Each bridge is a client of the relay over a connection inside the process, so it is held to the relay's limits and shows on the Clients page as `bridge <id>`. When the relay checks tokens (`--auth-port`), each bridge connects with a token of its own, made at start and never shown, that reads and writes its namespace and nothing else. A bridge that fails to start (a port in use, a device not plugged in) is tried again after 1 second, then 2, 4 and so on up to a minute; one whose settings are wrong waits until they change. On the way out the relay stops its bridges first, so their ports and devices are free when it exits or restarts.

When a bridge that sends starts, it receives the values already under its namespace and sends them out, its own earlier input included, so a desk with motorised faders takes the relay's values. An industrial gateway is the exception: it corrects those values from the device and never writes them to it (see [Writes](industrial.md#writes)).

If a bridge does not start, the console's Bridges page says why in its terms (the port is taken, the serial port is not there, nothing answered at the broker) and when it tries again. The form there also says whether a bridge's port is taken before it is saved.

Bridges a relay runs are not shared in a cluster: each pod runs those in its own file.

MIDI needs ALSA on Linux, so it has a feature of its own: `bridges-midi`.

### The Bridge App

Some things work differently in the app than with `clasp bridge`:

- A connection uses the router chosen in its form, one the app runs or a remote one added with **+ REMOTE**. If that router is unavailable, the connection says so and waits; it never uses another.
- Signal routes run only while the app is open.
- Bundles go to and from the router as separate values, so they are not applied all or none.
- A whole number from a client, such as `1.0` sent to sACN, is read as level 1, not as full: send `255` for full. Signal routes already send levels.
- After a reconnect, a connection that both receives and sends may send out the values it received before.
- Changes to a running local router take effect when the app restarts.
- **Export** (CLI) prints the `clasp bridge` command for each connection. Tokens and passwords in it are placeholders to fill in.
- Direct links, a 4.x feature that never forwarded anything, are gone. Saved ones, and those in old config files, become connections and signal routes; a route that needs a channel or controller number starts turned off.

## Address Mapping

External protocol addresses appear under a namespace prefix in the CLASP address space. This prevents collisions between protocols and makes the origin of each signal clear.

| Protocol | External Address | CLASP Address |
|---|---|---|
| OSC | `/synth/volume` | `/osc/synth/volume` |
| MQTT | `sensors/temp` | `/mqtt/sensors/temp` |
| MIDI | Channel 0 (the first), CC 74 | `/midi/default/ch/0/cc/74` |
| Art-Net | Universe 1, Channel 1 | `/artnet/1/1` |
| DMX | Universe 0, Channel 100 | `/dmx/0/100` |
| sACN | Universe 2, Channel 50 | `/sacn/2/50` |
| HTTP | PUT `/api/lights/on` | `/http/lights/on` |
| WebSocket | `{"address": "/app/status", "value": 1}` | `/app/status`, the address as given |
| Modbus | holding register 40001, named `count` | `/modbus/count`, the point's name |
| OPC UA | node `ns=2;s=Line1.Temp`, named `temp` | `/opcua/temp`, the point's name |
| OPC UA server | the variable `nsu=urn:clasp;s=/plant/line1/temp` | `/plant/line1/temp`, which it serves |
| Siemens S7 | `DB1.DBD0`, named `temp` | `/s7/temp`, the point's name |
| Mitsubishi MELSEC | device `D100`, named `temp` | `/melsec/temp`, the point's name |
| Omron FINS | address `D100`, named `temp` | `/fins/temp`, the point's name |
| Allen-Bradley Logix | tag `Oven_Temp`, named `temp` | `/logix/temp`, the point's name |
| Beckhoff TwinCAT (ADS) | symbol `MAIN.fTemp`, named `temp` | `/ads/temp`, the point's name |
| BACnet/IP | object `AV1`, named `setpoint` | `/bacnet/setpoint`, the point's name |
| KNX | group address `1/1/1 1.001`, named `kitchen` | `/knx/kitchen`, the point's name |
| IEC 104 | information object `100`, named `breaker` | `/iec104/breaker`, the point's name |
| IEC 61850 | `LD0/XCBR1.Pos.stVal[ST]`, named `breaker` | `/iec61850/breaker`, the point's name |
| IEC 61850 GOOSE | member `LD0/LLN0$GO$gcbTrip[1]`, named `breaker` | `/goose/breaker`, the point's name |
| CAN | DBC signal `EngineData.EngineSpeed` | `/can/enginedata/enginespeed`, its message and its name |
| J1939 | DBC signal `EEC1.EngineSpeed`, and `DM1` | `/j1939/eec1/enginespeed`, and `/j1939/dm1` with every node's trouble codes |
| CANopen | object `5 6000.1` of node 5, named `inputs` | `/canopen/inputs`, the point's name |
| M-Bus | record `5 energy` of the meter at address 5, named `heat` | `/mbus/heat`, the point's name, in kWh |
| Sparkplug B | metric `Temp` of node `Line3` in group `Plant1` | `/sparkplug/Plant1/Line3/Temp` |
| Sparkplug B edge node | the node's metric `line1/temp` | `/edge/line1/temp`, which it publishes |
| Zigbee2MQTT | the property `temperature` of the device `hall/sensor` | `/zigbee/hall/sensor/temperature` |
| Z-Wave JS UI | `targetValue` of Multilevel Switch on the node `dimmer` in `kitchen` | `/zwave/kitchen/dimmer/Multilevel_Switch/targetValue` |
| ChirpStack | the decoded field `temperature` of the device `basement` in the application `sensors` | `/lorawan/sensors/basement/temperature` |
| The Things Stack | the decoded field `temperature` of the device `basement` | `/ttn/basement/temperature` |
| MTConnect | data item `Xact` of the device `VMC-3Axis` | `/mtconnect/VMC-3Axis/Xact` |
| OPC UA PubSub | field `Temperature` of data set `Boiler` from publisher 2234 | `/pubsub/2234/Boiler/Temperature` |

These are the default namespaces. Every bridge can use another: `-o namespace=/stage` with `clasp bridge`, the Namespace field in the Bridge app (Socket.IO has none there), or the bridge's config from Rust. Give two bridges of one protocol different namespaces (for example `/stage` and `/foh`), so that each sends only its own addresses. A relay refuses a second industrial gateway in a namespace one already has. The relay's embedded MQTT and OSC adapters take `--mqtt-namespace` and `--osc-namespace`.

## Signal Type Mapping

Each protocol's native message types map to CLASP signal types:

| Protocol | Message Type | CLASP Signal Type |
|---|---|---|
| OSC | message | Param (a SET) |
| OSC | bundle | a bundle of SETs, applied all or none |
| MIDI | CC, Pitch Bend | Param (a SET) |
| MIDI | Note On / Off, Program Change, clock, transport | Event |
| MQTT | every message, retained or not | Param (a SET) |
| Art-Net | DMX frame | a SET for each channel that changed |
| sACN | DMX frame | a SET for each channel that changed |
| DMX | none (output only) | SETs set channels |
| HTTP | PUT | Param (a SET) |
| HTTP | POST | Event |
| HTTP | GET | none: answered from the values the bridge holds |
| WebSocket | JSON message | Param (a SET) |
| Modbus | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| OPC UA | a data change from a subscription | Param (a SET); changes the server sends together go together in a bundle |
| OPC UA server | a client's write to a variable | Param (a SET), with `writes` on |
| Siemens S7 | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| Mitsubishi MELSEC | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| Omron FINS | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| Allen-Bradley Logix | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| Beckhoff TwinCAT (ADS) | a point that changed | Param (a SET); changes from one poll go together in a bundle |
| BACnet/IP | a point that changed, or a change of value the device sent | Param (a SET); changes from one poll go together in a bundle |
| KNX | a group write or answer on the bus | Param (a SET) for each point on that group address |
| IEC 104 | a spontaneous or interrogated value from the station | Param (a SET) with the station's quality |
| IEC 61850 | a value read, or sent in a report | Param (a SET) with its data object's quality |
| IEC 61850 GOOSE | a GOOSE message with a new state | Param (a SET) for each member that changed, with its quality |
| CAN | a frame on the bus | Param (a SET) for each signal in it |
| J1939 | a parameter group from any node, put back together if long | Param (a SET) for each signal in it; a map by node for trouble codes |
| CANopen | an object read with SDO, or a PDO, heartbeat or emergency the node sent | Param (a SET); a node's state from its heartbeat, an emergency as a map |
| M-Bus | a meter's record that changed, read on a schedule | Param (a SET), in the quantity's unit; a meter's error makes its values uncertain |
| Sparkplug B | a metric in a birth or data message | Param (a SET); a message's metrics go together in a bundle |
| Sparkplug B edge node | a host's command to a metric | Param (a SET), with `writes` on |
| Zigbee2MQTT | a device's state message | Param (a SET) for each property; changes from one message go together in a bundle |
| Zigbee2MQTT | a button's `action` | Event |
| Z-Wave JS UI | a value update | Param (a SET) |
| Z-Wave JS UI | a stateless value (a scene button, a notification event) | Event |
| MTConnect | an observation the agent holds | Param (a SET); one ask's go together in a bundle |
| OPC UA PubSub | a data set message's fields; an event data set | Param (a SET), one message's fields together in a bundle; an Event at the data set's address |
| ChirpStack, The Things Stack | an uplink | Param (a SET) for each decoded field and radio point; an uplink's go together in a bundle |

For the DMX-style bridges, a number is a channel level from 0 to 255 on DMX and Art-Net, whether an integer or a float. sACN keeps its own rule: an integer is a level, and a float is a fraction of full (0.5 is 127, 1.0 is 255). See each page.

## Available Bridges

| Bridge | Transport | Page |
|---|---|---|
| OSC | UDP | [OSC Bridge](osc.md) |
| MIDI | USB / virtual | [MIDI Bridge](midi.md) |
| MQTT | TCP; TLS to an `mqtts://` broker, or on the relay with `--mqtt-tls`, `--cert` and `--key` | [MQTT Bridge](mqtt.md) |
| Art-Net | UDP | [Art-Net Bridge](artnet.md) |
| DMX | USB serial | [DMX Bridge](dmx.md) |
| sACN | UDP multicast | [sACN Bridge](sacn.md) |
| HTTP | TCP | [HTTP Bridge](http.md) |
| WebSocket | TCP | [WebSocket Bridge](websocket.md) |
| Socket.IO | TCP | none yet; see the [CLI reference](../reference/clasp-cli.md#clasp-bridge) |
| Modbus TCP and RTU | TCP; RS-485 serial | [Modbus Gateway](modbus.md), [Industrial Gateways](industrial.md) |
| OPC UA, client and server | TCP (`opc.tcp`), signed and encrypted if asked | [OPC UA Gateway](opcua.md), [Industrial Gateways](industrial.md) |
| Siemens S7 | TCP port 102 (S7comm, PUT/GET) | [Siemens S7 Gateway](s7.md), [Industrial Gateways](industrial.md) |
| Mitsubishi MELSEC | TCP or UDP, the port the PLC opens (MC protocol, SLMP; 3E or 4E, binary or ASCII) | [Mitsubishi MELSEC Gateway](melsec.md), [Industrial Gateways](industrial.md) |
| Omron FINS | UDP or TCP port 9600 (FINS/UDP, FINS/TCP) | [Omron FINS Gateway](fins.md), [Industrial Gateways](industrial.md) |
| Allen-Bradley Logix | TCP port 44818 (EtherNet/IP, CIP) | [Allen-Bradley Logix Gateway](logix.md), [Industrial Gateways](industrial.md) |
| Beckhoff TwinCAT (ADS) | TCP port 48898 (AMS/ADS); UDP 48899 to ask the PLC's NetId | [Beckhoff TwinCAT (ADS) Gateway](ads.md), [Industrial Gateways](industrial.md) |
| BACnet/IP | UDP port 47808 | [BACnet/IP Gateway](bacnet.md), [Industrial Gateways](industrial.md) |
| KNX | KNXnet/IP: tunnelling over UDP or TCP port 3671, or routing on multicast 224.0.23.12 | [KNX Gateway](knx.md), [Industrial Gateways](industrial.md) |
| IEC 104 | TCP to the outstation, port 2404 | [IEC 104 Gateway](iec104.md), [Industrial Gateways](industrial.md) |
| IEC 61850 | MMS over TCP to the IED, port 102 | [IEC 61850 Gateway](iec61850.md), [Industrial Gateways](industrial.md) |
| IEC 61850 GOOSE | Ethernet multicast (EtherType 0x88B8) on the station bus, listened to raw; or a pcap file | [IEC 61850 GOOSE Gateway](iec61850-goose.md), [Industrial Gateways](industrial.md) |
| CAN | An slcan adapter on a serial port or behind a TCP serial server, or SocketCAN on Linux | [CAN Gateway](can.md), [Industrial Gateways](industrial.md) |
| J1939 | The same as CAN, at 250 kbit/s | [J1939 Gateway](j1939.md), [Industrial Gateways](industrial.md) |
| CANopen | The same as CAN, at 125 kbit/s unless set | [CANopen Gateway](canopen.md), [Industrial Gateways](industrial.md) |
| M-Bus | A level converter on a serial port (2400 baud, 8E1), or an M-Bus gateway or serial server on TCP | [M-Bus Gateway](mbus.md), [Industrial Gateways](industrial.md) |
| Sparkplug B, host and edge node | MQTT 3.1.1 over TCP; TLS to an `mqtts://` broker | [Sparkplug B Gateway](sparkplug.md), [Industrial Gateways](industrial.md) |
| Zigbee2MQTT | MQTT 3.1.1, as for Sparkplug B | [Zigbee2MQTT Gateway](zigbee2mqtt.md) |
| Z-Wave JS UI | MQTT 3.1.1, as for Sparkplug B | [Z-Wave JS UI Gateway](zwave-js-ui.md) |
| ChirpStack and The Things Stack (LoRaWAN) | MQTT 3.1.1, as for Sparkplug B | [LoRaWAN Gateways](lorawan.md) |
| MTConnect | HTTP or HTTPS to the agent, port 5000 unless set | [MTConnect Gateway](mtconnect.md) |
| OPC UA PubSub | UADP on UDP (a multicast group joined, or unicast), port 4840 unless set; UADP or JSON on an MQTT broker | [OPC UA PubSub Gateway](opcua-pubsub.md) |

These bridges are provided by the `clasp-bridge` crate, with each protocol behind a feature flag (`osc`, `midi`, `artnet`, `dmx`, `sacn`, `mqtt`, `http`, `websocket`, `socketio`). Industrial gateways come from the `clasp-industrial` crate (`modbus`, `modbus-rtu`, `opcua`, `opcua-server`, `s7`, `melsec`, `fins`, `logix`, `ads`, `bacnet`, `knx`, `iec104`, `iec61850`, `iec61850-goose`, `can` for CAN, J1939 and CANopen, `mbus`, `sparkplug` for both Sparkplug bridges, and `mqtt-profiles` for Zigbee2MQTT, Z-Wave JS UI, ChirpStack and The Things Stack, `mtconnect`, and `opcua-pubsub`). `clasp bridge` and the Bridge app's service are built with all of them.

## Next Steps

- Read individual bridge pages for protocol-specific details, CLI usage, and configuration
- See [Router Configuration](../reference/router-config.md) for embedded bridge setup
- See the individual bridge pages above for address mapping and value transform options
