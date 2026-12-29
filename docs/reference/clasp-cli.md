---
title: CLASP CLI Reference
description: Complete clasp command-line reference
order: 3
---

# CLASP CLI Reference

Reference for the `clasp` CLI tool. Used for launching protocol bridges, publishing and subscribing to signals, managing keys and tokens, and running debug listeners. It does not include a router: run [`clasp-relay`](relay-cli.md) for that.

The CLI is built from the `clasp-cli` crate in `crates/clasp-cli/`.

## Global Options

| Flag | Default | Description |
|------|---------|-------------|
| `-c`, `--config` | none | Configuration file path |
| `-l`, `--log-level` | `info` | Log level (`trace`, `debug`, `info`, `warn`, `error`) |
| `--json-logs` | off | Output logs as JSON |

## clasp server

Start a debug listener that prints what CLASP clients send to it. It is not a router: it does not keep state, route messages between clients or answer subscriptions, so clients and bridges cannot talk to each other through it. For a router, run [`clasp-relay`](relay-cli.md), which serves WebSocket on port 7330 by default.

```
clasp server [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-p`, `--protocol` | `quic` | Protocol to serve (`quic`, `tcp`, `websocket`) |
| `-b`, `--bind` | `0.0.0.0` | Bind address |
| `-P`, `--port` | `7331` | Port number |

In QUIC mode, a self-signed certificate is generated for development and each connection event is printed. In TCP mode, each decoded message is printed. In WebSocket mode, the listener uses the `clasp-bridge` WebSocket bridge internally and prints each event.

```bash
# Print what QUIC clients send on port 7331
clasp server

# Print what WebSocket clients send on port 8080
clasp server --protocol websocket --port 8080
```

## clasp osc

Listen for OSC and print each message as a CLASP signal. It does not connect to a router; to bridge OSC to a router, use [`clasp bridge -b osc`](#clasp-bridge).

```
clasp osc [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-p`, `--port` | `9000` | UDP port to listen on |
| `-b`, `--bind` | `0.0.0.0` | Bind address |

```bash
clasp osc --port 9000
```

## clasp mqtt

Connect to an MQTT broker and print each message as a CLASP signal. It does not connect to a router; to bridge MQTT to a router, use [`clasp bridge -b mqtt`](#clasp-bridge).

```
clasp mqtt [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-H`, `--host` | `localhost` | MQTT broker host |
| `-p`, `--port` | `1883` | MQTT broker port |
| `--client-id` | `clasp-cli-<pid>` | Client ID for the MQTT connection. `-c ID` written after `mqtt` also sets it, as in 4.5; before the subcommand `-c` is the global `--config` |
| `-t`, `--topic` | `#` | Topics to subscribe to (supports MQTT wildcards, repeatable) |

```bash
clasp mqtt --host broker.local --topic "sensors/#" --topic "lights/#"
```

## clasp http

Start an HTTP REST API server and print each request as a CLASP signal. It does not connect to a router; to bridge HTTP to a router, use [`clasp bridge -b http`](#clasp-bridge).

```
clasp http [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-b`, `--bind` | `127.0.0.1:3000` | Bind address (host:port). Another address than loopback needs `--token` or `--allow-unauthenticated`. |
| `--base-path` | `/api` | Base path for API endpoints (long form only) |
| `--token` | `$CLASP_HTTP_TOKEN` | Bearer token every request but health must carry |
| `--cors-origin` | none | Browser origin allowed to call the API; repeat for more, `*` for any |
| `--allow-unauthenticated` | off | Listen on a non-loopback address without a token |

Endpoints created:

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `{base}/signals` | List all signals |
| `GET` | `{base}/*path` | Get signal value |
| `PUT` | `{base}/*path` | Set signal value |
| `POST` | `{base}/*path` | Publish event |
| `DELETE` | `{base}/*path` | Remove a signal (sets it to null) |
| `GET` | `{base}/health` | Health check |

```bash
CLASP_HTTP_TOKEN=... clasp http --bind 0.0.0.0:3000 --base-path /api
```

## clasp websocket

Start a WebSocket server or client and print each message as a CLASP signal. It does not connect to a router; to bridge to a router, use [`clasp bridge -b websocket`](#clasp-bridge).

```
clasp websocket [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-m`, `--mode` | `server` | Mode: `server` or `client` |
| `-u`, `--url` | `0.0.0.0:8080` | URL (ws://... for client) or bind address for server |

```bash
# Server mode
clasp websocket --mode server --url 0.0.0.0:8080

# Client mode
clasp websocket --mode client --url ws://router.local:7330
```

## clasp midi

There is no separate MIDI command; use [`clasp bridge -b midi`](#clasp-bridge).

## clasp pub

Send one value to a CLASP router and exit.

```
clasp pub [OPTIONS] <ADDRESS> <VALUE>
```

| Flag | Default | Description |
|------|---------|-------------|
| `-s`, `--server` | `ws://localhost:7330` (env `CLASP_ROUTER`) | Router URL |
| `--event` | off | Publish an event instead of setting a parameter |
| `--token` | env `CLASP_TOKEN` | Token for the router, if it requires one |

`VALUE` is parsed as JSON; if it is not valid JSON it is sent as a string. Without `--event` the value is sent as a SET, so it becomes the parameter's current value.

```bash
clasp pub /lights/main/brightness 0.75
clasp pub /cue/fire '{"scene":"intro"}' --event --server ws://router:7330
```

## clasp sub

Subscribe to a pattern on a CLASP router and print each update until Ctrl-C. Without a pattern it subscribes to `/**`.

```
clasp sub [OPTIONS] [PATTERN]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-s`, `--server` | `ws://localhost:7330` (env `CLASP_ROUTER`) | Router URL |
| `--token` | env `CLASP_TOKEN` | Token for the router, if it requires one |

Each update is printed on one line as `ADDRESS VALUE`, with the value as JSON. On a relay that requires tokens, the token needs a `read` or `admin` scope covering the pattern. A `write` scope alone does not allow SUBSCRIBE.

```bash
clasp sub '/lights/**' --server ws://router:7330
clasp sub '/sensors/temperature/*'
```

## clasp bridge

Run a protocol bridge connected to a CLASP router. What the bridge receives from its protocol is sent to the router under the protocol's namespace; SETs the router delivers under that namespace are sent out through the bridge. Every protocol also takes `-o namespace=/stage/osc` to use another prefix. The bridge is built the same way as in the Bridge app, so a protocol takes the same options in both.

```
clasp bridge -b <PROTOCOL> [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-b`, `--bridge-type` | required (env `CLASP_BRIDGE_PROTOCOL`) | `osc`, `midi`, `artnet`, `sacn`, `dmx`, `mqtt`, `websocket`, `http`, `socketio`, `modbus`, `modbus-rtu`, `opcua`, `opcua-server`, `s7`, `melsec`, `fins`, `logix`, `ads`, `bacnet`, `knx`, `iec104`, `iec61850`, `iec61850-goose`, `can`, `j1939`, `canopen`, `mbus`, `sparkplug`, `sparkplug-edge`, `zigbee2mqtt`, `zwave-js-ui`, `chirpstack`, `ttn`, `mtconnect`, `opcua-pubsub` |
| `-a`, `--addr` | per protocol (env `CLASP_BRIDGE_ADDR`) | The protocol side: bind address, URL, broker, device, MIDI port or serial port (table below) |
| `--output` | none (env `CLASP_BRIDGE_OUTPUT`) | OSC, MIDI and Art-Net: where to send output of the same protocol. Without it OSC and Art-Net only receive; MIDI sends to the first output port. |
| `-r`, `--router` | `ws://localhost:7330` (env `CLASP_ROUTER`) | CLASP router URL |
| `--token` | env `CLASP_TOKEN` | Token for the router, if it requires one. `--help` does not print the variable's value. |
| `--browse [NODE]` | off | OPC UA, Logix, ADS, BACnet, IEC 61850, M-Bus and CANopen: look through the device under `NODE` (a node id; a tag, structure or `Program:Name`; a TwinCAT program, list or symbol such as `MAIN`; a BACnet object; a logical device or node of an IED, `BAY1LD0/XCBR1`; `search`, or a meter, on an M-Bus; a node, `5`, on a CANopen network; the top when left out) and print what is there instead of running. Never connects to the router. See [Finding Points](../protocols/opcua.md#finding-points), [Finding the Tags](../protocols/logix.md#finding-the-tags), [Finding the Symbols](../protocols/ads.md#finding-the-symbols), [BACnet/IP](../protocols/bacnet.md#quick-start) and [Searching](../protocols/mbus.md#searching) an M-Bus, and [CANopen](../protocols/canopen.md#quick-start). OPC UA PubSub: listen for `browse_ms` (5 s) and list the publishers heard, a publisher's data sets (`2234`), or a data set's fields (`2234/Boiler`); see [OPC UA PubSub](../protocols/opcua-pubsub.md#quick-start). GOOSE: listen for `browse_ms` (5 s), or read a capture through, and list the streams heard, a stream's members (`LD0/LLN0$GO$gcbTrip`), or a member's parts; see [Finding Streams](../protocols/iec61850-goose.md#finding-streams). |
| `--as-csv` | off | With `--browse`, print the variables found as a points CSV, for `-o points_csv=@points.csv` |
| `-o`, `--opt` | none | Protocol option as `key=value`, repeatable. JSON arrays, objects, `true`, `false` and plain numbers (`3`, `[1,2]`) are taken as JSON; anything else is a string (`007` stays a string). A value starting with `@` is read from the file it names (`-o points=@points.json`), and taken the same way; `@@` starts a value that begins with `@`. |

| Protocol | Namespace | `--addr` (default) | Options |
|----------|-----------|--------------------|---------|
| `osc` | `/osc` | UDP bind address (`0.0.0.0:9000`) | none |
| `midi` | `/midi/default` | Part of the input port's name (first input) | none |
| `artnet` | `/artnet` | UDP bind address (`0.0.0.0:6454`) | `universe` (the port address; without `universe`, `subnet` and `net` every universe is received), `subnet` and `net` (with either, `universe` is 0 to 15 within the subnet; each 0 unless set) |
| `sacn` | `/sacn` | Bind address (all interfaces, port 5568) | `mode` (`receiver`, `sender`, `bidirectional`; default `receiver`), `universes` (default `[1]`), `priority` (100), `source_name`, `multicast` (true), `unicast_destinations` (each `ip` or `ip:port`; the port is 5568 if left out) |
| `dmx` | `/dmx` | Serial port (required) | `interface` (`enttec-pro`, `open-dmx`, `ftdi`, `virtual`; default `virtual`, which drives no hardware and reports no error, so set it for real output), `universe` (0), `refresh_rate` (40) |
| `mqtt` | `/mqtt` | Broker `host:port` (`localhost:1883`) | `topics` (default `["#"]`), `username`, `password`, `tls_ca` (a CA file, with a broker address starting `mqtts://`), `client_id` (`clasp-bridge-cli-<pid>`), `qos` (0), `keep_alive` (60 seconds) |
| `websocket` | `/ws` | Bind address, or URL in client mode (`127.0.0.1:8080`; pass `-a 0.0.0.0:8080` to accept connections from other hosts) | `mode` (`server` or `client`) |
| `http` | `/http` | Bind address (`127.0.0.1:3000`). An address other hosts can reach needs a `token` | `token` (clients send it as a bearer token), `allow_unauthenticated` (false), `base_path` (`/api`), `cors` (true), `cors_origins` |
| `socketio` | `/socketio` | Socket.IO server URL (required) | `sio_namespace` (`/`), `events` (`["message"]`), `auth` |
| `modbus` | `/modbus` | The device, `host` or `host:port` (port 502), required | `points` or `points_csv` (required), `unit` (1), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (1000), `write_multiple`, `framing` (`tcp` or `rtu`), `max_gap`, `max_block`. See [Modbus](../protocols/modbus.md). |
| `modbus-rtu` | `/modbus` | Serial port (required) | As `modbus` without `framing`, plus `baud` (19200), `parity` (`even`), `data_bits` (8), `stop_bits` (1) |
| `opcua` | `/opcua` | The server's endpoint, `opc.tcp://host:port/path` (`opc.tcp://` and port 4840 added if left out), required | `points` or `points_csv` (required), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (5000), `security_policy` (`None`), `security_mode`, `username`, `password`, `pki_dir` (`pki/opcua`), `trust` (`first`). See [OPC UA](../protocols/opcua.md). |
| `opcua-server` | `/plant` | Where it listens (`127.0.0.1:4840`; `:4840` for every interface) | `writes` (false), `endpoint_host`, `security` (`none` or `encrypt`), `username`, `password`, `trust_clients` (false), `pki_dir` (`pki/opcua-server/<id>`), `namespace_uri` (`urn:clasp`). See [Serving the Router](../protocols/opcua.md#serving-the-router). |
| `s7` | `/s7` | The PLC, `host` or `host:port` (port 102), required | `points` or `points_csv` (required; a TIA Portal tag table works), `rack` (0), `slot` (1), `connection` (`pg`, `op`, `basic`), `local_tsap` and `remote_tsap` (for a LOGO!, instead of rack and slot), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (3000), `max_gap`, `max_block` (222). See [Siemens S7](../protocols/s7.md) |
| `melsec` | `/melsec` | The PLC, `host:port`, the port its Ethernet settings open for MC protocol, required | `points` or `points_csv` (required), `series` (`q`, `iqr` or `iqf`), `code` (`binary` or `ascii`), `transport` (`tcp` or `udp`), `frame` (`3e` or `4e`), `network` (0), `station` (255), `module_io` (`03FF`), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (3000), `max_gap`, `max_block` (960 words, 7168 bits). See [Mitsubishi MELSEC](../protocols/melsec.md) |
| `fins` | `/fins` | The PLC, `host` or `host:port` (port 9600), required | `points` or `points_csv` (required), `transport` (`udp` or `tcp`), `node` (from the PLC's IP address, or told over TCP), `local_node`, `network` (0), `unit` (0), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (3000), `max_gap`, `max_block` (999). See [Omron FINS](../protocols/fins.md) |
| `knx` | `/knx` | The KNX IP interface, `host` or `host:port` (port 3671); for routing this computer's interface, or empty | `points` or `points_csv` (required; an ETS group address export is taken), `connection` (`tunnel`, `tcp` or `routing`), `writes` (false), `read_on_start` (true), `read_gap_ms` (50), `individual_address` (15.15.250), `local_ip`, `timeout_ms` (5000). See [KNX](../protocols/knx.md) |
| `can` | `/can` | An slcan adapter's serial port, `tcp://host:port` for one behind a serial server, or a SocketCAN interface (`can0`, Linux) | `dbc` (the DBC file, `@file.dbc`; with no points every signal is one), `points` or `points_csv` (`Message.Signal`, or `0x123 8\|16@1- (0.1,0)`), `writes` (false), `bitrate` (500000), `listen_only` (false), `stale_ms` (three DBC cycle times), `serial_baud` (115200), `timeout_ms` (2000). See [CAN](../protocols/can.md) |
| `j1939` | `/j1939` | The same as `can` | The `can` options, with `bitrate` 250000, plus `address` (249, the source address requests and writes go from) and `request_s` (10). Sources: `EEC1.EngineSpeed`, `... from 0` for one node, `... request` to ask for it; `DM1`, `DM2`, `VIN`, `nodes`. With no points every DBC signal is one, and DM1. See [J1939](../protocols/j1939.md) |
| `canopen` | `/canopen` | The same as `can` | `points` or `points_csv` (required; `5 6041`, `5 6000.1`, `5 Statusword` with an EDS file, `5 6064 sdo`, `5 state`, `5 emcy`), `eds` (`@file.eds`, or an object by node), `interval_ms` (1000), `groups`, `writes` (false), `start` (false), `sync_ms` (off), `pdo` (true), `bitrate` (125000), `sdo_timeout_ms` (500), `serial_baud` (115200), `timeout_ms` (2000). See [CANopen](../protocols/canopen.md) |
| `mbus` | `/mbus` | A level converter's serial port, or `tcp://host:port` for an M-Bus gateway or serial server, required | `points` or `points_csv` (required; `5 energy`, `12345678 volume storage 1`, `5 record 3`, `5 status`, `5 meter`), `interval_ms` (60000), `groups`, `baud` (2400), `slack_ms` (50, or 300 over TCP), `retries` (2). Read only. See [M-Bus](../protocols/mbus.md) |
| `iec104` | `/iec104` | The outstation, `host` or `host:port` (port 2404), required | `points` or `points_csv` (required; a written point names its command, `5000 single sbo`), `common_address` (1), `writes` (false), `interrogate` (true), `interrogation_s`, `counter_interrogation_s`, `timeout_ms` (10000). See [IEC 104](../protocols/iec104.md) |
| `iec61850` | `/iec61850` | The IED, `host` or `host:port` (port 102), required | `points` or `points_csv` (required; `LD0/MMXU1.TotW.mag.f[MX]`, a control `LD0/CSWI1.Pos[CO]`), `reports` (report control blocks, `LD0/LLN0$BR$brcb01`), `logs` (log control blocks, entries as events at `_log/<block>`), `log_from` (`now`), `files` (an IED directory watched, new files as events at `_files`), `files_to` (where to save them), `interval_ms` (1000), `groups`, `writes` (false), `originator` (`clasp`), `origin` (`remote`), `timeout_ms` (5000). See [IEC 61850](../protocols/iec61850.md) |
| `iec61850-goose` | `/goose` | The network interface the station bus arrives on (`eth0`), which takes root or `CAP_NET_RAW`; none with `capture` | `points` or `points_csv` (data set members by place, `LD0/LLN0$GO$gcbTrip[1]q[2]`), or `scl` (the station's SCD: every GOOSE member, and each stream's address), `ied`, `streams`, `capture` (a pcap file played instead), `simulation` (false), `wait_ms` (10000), `browse_ms` (5000). Read only. See [IEC 61850 GOOSE](../protocols/iec61850-goose.md) |
| `logix` | `/logix` | The device in front of the controller, `host` or `host:port` (port 44818), required | `points` or `points_csv` (required; a Studio 5000 tag export works), `slot` (0) or `route` (`1,2,2,10.0.0.9,1,0`, or `direct` for a Micro800), `messaging` (`connected` or `unconnected`), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (3000). See [Allen-Bradley Logix](../protocols/logix.md) |
| `ads` | `/ads` | The PLC, `host` or `host:port` (port 48898), required; it needs a route for this computer | `points` or `points_csv` (required), `ams_net_id` (this computer's address and `.1.1`), `target_net_id` (asked of the PLC), `ams_port` (851; 801 for TwinCAT 2), `notify` (false: the PLC sends changes), `interval_ms` (1000), `groups`, `writes` (false), `timeout_ms` (3000). See [Beckhoff TwinCAT (ADS)](../protocols/ads.md) |
| `bacnet` | `/bacnet` | The device, `host` or `host:port` (UDP port 47808), required | `points` or `points_csv` (required), `device_id`, `priority` (16), `interval_ms` (1000), `groups`, `writes` (false), `cov` (false), `cov_lifetime_s` (300), `status_flags` (true), `batch` (20), `local_port` (any), `interface`, `timeout_ms` (3000), `retries` (1). See [BACnet/IP](../protocols/bacnet.md) |
| `sparkplug` | `/sparkplug` | The MQTT broker, `host:port` (`localhost:1883`), `mqtts://` for TLS | `group` (one or a list; all when left out), `host_id` (`clasp-<id>`), `writes` (false), `rebirth` (true), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. See [Sparkplug B](../protocols/sparkplug.md). |
| `sparkplug-edge` | `/edge` | The MQTT broker, as for `sparkplug` | `group` (`CLASP`), `node` (the bridge's id, which changes at each run: give one), `primary_host`, `writes` (false), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. See [Edge Node](../protocols/sparkplug.md#edge-node). |
| `zigbee2mqtt` | `/zigbee` | The MQTT broker Zigbee2MQTT publishes to, as for `sparkplug` | `base_topic` (`zigbee2mqtt`), `writes` (false), `read_on_start` (true), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. See [Zigbee2MQTT](../protocols/zigbee2mqtt.md). |
| `zwave-js-ui` | `/zwave` | The MQTT broker Z-Wave JS UI's gateway publishes to | `prefix` (`zwave`), `gateway_name` (learned), `writes` (false), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. See [Z-Wave JS UI](../protocols/zwave-js-ui.md). |
| `chirpstack` | `/lorawan` | The MQTT broker of ChirpStack's MQTT integration | `application` (every one), `stale_minutes`, `writes` (false, for downlinks), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. See [LoRaWAN](../protocols/lorawan.md). |
| `ttn` | `/ttn` | The cluster's MQTT server (`mqtts://eu1.cloud.thethings.network`) | `username` (`<app id>@ttn`), `password` (an API key), `application` (the username), `stale_minutes`, `writes` (false, for downlinks), `client_id`, `keep_alive` (30), `tls_ca`. See [LoRaWAN](../protocols/lorawan.md). |
| `mtconnect` | `/mtconnect` | The agent, a URL or `host:port` (port 5000), required | `devices` (all), `paths` (false), `agent` (false), `interval_ms` (1000), `stream` (false: the agent sends changes on one request), `count` (1000), `timeout_ms` (5000). Read only. See [MTConnect](../protocols/mtconnect.md). |
| `opcua-pubsub` | `/pubsub` | Where publishers send: `opc.udp://239.0.0.1:4840` (a group, joined on every network), `opc.udp://0.0.0.0:4840` (this machine), or a broker, `mqtt://` or `mqtts://` | `interface` (UDP), `topics` (`opcua/#`, broker), `publishers` (all), `datasets`, `discovery` (true), `stale_ms`, `browse_ms` (5000), `username`, `password`, `client_id`, `keep_alive` (30), `tls_ca`. Read only. See [OPC UA PubSub](../protocols/opcua-pubsub.md). |

```bash
# OSC from a mixer into the router
clasp bridge -b osc -a 0.0.0.0:8000 -r ws://router:7330

# Receive sACN universes 1 and 2
clasp bridge -b sacn -o 'universes=[1,2]'

# Drive an ENTTEC DMX USB Pro from /dmx/1/{channel}
clasp bridge -b dmx -a /dev/tty.usbserial-EN123456 -o interface=enttec-pro -o universe=1

# MQTT sensors into the router
clasp bridge -b mqtt -a broker.local:1883 -o 'topics=["sensors/#"]'

# A PLC's registers as /plant/press1/*, points from a file
clasp bridge -b modbus -a 10.0.0.5 -o namespace=/plant/press1 -o points=@points.json

# An OPC UA server's nodes as /plant/line1/*, signed and encrypted
clasp bridge -b opcua -a opc.tcp://10.0.0.7:4840 -o namespace=/plant/line1 -o security_policy=Basic256Sha256 -o points=@points.json

# The router's /plant params served to SCADA as an OPC UA server, on every interface
clasp bridge -b opcua-server -a :4840 -o namespace=/plant -o security=encrypt -o username=scada -o password=@scada.pw

# An S7-300's data block 1 as /plant/oven/*, the CPU in slot 2
clasp bridge -b s7 -a 10.0.0.8 -o slot=2 -o namespace=/plant/oven -o points=@points.json

# An FX5's devices as /plant/press/*, on the port its SLMP settings open
clasp bridge -b melsec -a 192.168.3.250:5000 -o series=iqf -o namespace=/plant/press -o points=@points.json

# A KNX project's group addresses from an ETS export, as /home/*
clasp bridge -b knx -a 10.0.0.40 -o namespace=/home -o points_csv=@group-addresses.csv

# Every signal of a DBC file from a CANable adapter, as /car/*
clasp bridge -b can -a /dev/ttyACM0 -o namespace=/car -o bitrate=500000 -o dbc=@engine.dbc

# A truck's J1939 bus: every DBC signal and every node's trouble codes, as /truck/*
clasp bridge -b j1939 -a /dev/ttyACM0 -o namespace=/truck -o dbc=@j1939.dbc

# A CANopen I/O module at node 5, named from its EDS file, as /line/*
clasp bridge -b canopen -a /dev/ttyACM0 -o namespace=/line -o eds=@io-module.eds \
  -o 'points=[{"name":"inputs","source":"5 Read input 8 bit Input 1"},{"name":"state","source":"5 state"}]'

# A heat meter on an M-Bus, by the number printed on it, as /plant/*
clasp bridge -b mbus -a /dev/ttyUSB0 -o namespace=/plant \
  -o 'points=[{"name":"heat","source":"12345678 energy"},{"name":"supply","source":"12345678 flow temperature"}]'

# A substation RTU's breaker and feeder current as /grid/*, commands on
clasp bridge -b iec104 -a 10.0.0.30 -o namespace=/grid -o writes=true \
  -o 'points=[{"name":"breaker","source":"100"},{"name":"current","source":"200"},{"name":"trip","source":"5000 single sbo","access":"write"}]'

# An Omron CJ2's memory as /plant/pack/*, over FINS/TCP
clasp bridge -b fins -a 192.168.250.1 -o transport=tcp -o namespace=/plant/pack -o points=@points.json

# A ControlLogix in slot 3 behind the 1756-EN2T at 10.0.0.20, its tags as /plant/line2/*
clasp bridge -b logix -a 10.0.0.20 -o slot=3 -o namespace=/plant/line2 -o points=@points.json

# A TwinCAT 3 PLC's symbols as /plant/press/*, after a route for this computer on it
clasp bridge -b ads -a 10.0.0.30 -o namespace=/plant/press -o points=@points.json

# An air handler's objects over BACnet/IP, its setpoint commanded at priority 8
clasp bridge -b bacnet -a 10.0.0.40 -o priority=8 -o writes=true -o points=@ahu.json

# Every edge node in the Sparkplug group Plant1 as /sparkplug/Plant1/*
clasp bridge -b sparkplug -a 10.0.0.9:1883 -o group=Plant1

# The router's /lights params as the Sparkplug edge node Show/Desk
clasp bridge -b sparkplug-edge -a 10.0.0.9:1883 -o namespace=/lights -o group=Show -o node=Desk

# Every Zigbee device and group from Zigbee2MQTT as /zigbee/<name>/*, settable
clasp bridge -b zigbee2mqtt -a 10.0.0.9:1883 -o writes=true

# A Things Network application's devices as /ttn/<device>/*, the API key read from a file
clasp bridge -b ttn -a mqtts://eu1.cloud.thethings.network -o username=farm-sensors@ttn -o password=@ttn-key.txt

# The machine tools behind an MTConnect agent as /shop/<machine>/*
clasp bridge -b mtconnect -a http://10.0.0.20:5000 -o namespace=/shop

# OPC UA PubSub data sets sent to a multicast group, as /line2/<publisher>/<data set>/*
clasp bridge -b opcua-pubsub -a opc.udp://239.0.0.1:4840 -o namespace=/line2
```

The router may echo a write back to the client that made it; the bridge does not send a value it just received back out through its protocol.

## clasp key

Manage Ed25519 keypairs for capability and entity tokens.

### clasp key generate

Generate a new Ed25519 keypair. The signing key is hex-encoded (64 hex characters = 32 bytes).

```
clasp key generate [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-o`, `--out` | stdout | Output file path for the signing key |

If `--out` is specified, the signing key is written to the file with `0600` permissions (Unix). The public key is printed to stderr in both cases.

```bash
# Generate and save to file
clasp key generate --out mykey.sk

# Generate and pipe to another command
clasp key generate > mykey.sk
```

### clasp key show

Display the public key for a signing key file.

```
clasp key show [OPTIONS] <PATH>
```

| Flag | Default | Description |
|------|---------|-------------|
| `--format` | `hex` | Output format: `hex` or `did` (did:key multicodec) |

```bash
clasp key show mykey.sk
clasp key show mykey.sk --format did
```

## clasp token

Manage CPSK (pre-shared key) tokens. Tokens are stored in a local JSON file.

```
clasp token [OPTIONS] <SUBCOMMAND>
```

| Flag | Default | Description |
|------|---------|-------------|
| `--file` | `~/.config/clasp/tokens.json` | Token file path. The default is `clasp/tokens.json` in the platform's config directory: `~/.config` on Linux, `~/Library/Application Support` on macOS |

### clasp token create

Create a new CPSK token.

```
clasp token create [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-s`, `--scopes` | required | Scopes (comma-separated, e.g., `"read:/**,write:/lights/**"`) |
| `-e`, `--expires` | none (never) | Expiration duration (e.g., `7d`, `24h`, `30m`) |
| `--subject` | none | Subject/description for the token |

The generated token string (prefixed `cpsk_`) is printed to stdout.

```bash
clasp token create --scopes "read:/**,write:/lights/**" --expires 7d --subject "lighting-desk"
```

### clasp token list

List all stored CPSK tokens.

```
clasp token list [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--show-expired` | off | Include expired tokens in the listing |

### clasp token show

Show details of a specific token (by exact match or prefix).

```
clasp token show <TOKEN>
```

### clasp token revoke

Remove a token from the local store (by exact match or prefix).

```
clasp token revoke <TOKEN>
```

### clasp token prune

Remove all expired tokens from the local store.

```
clasp token prune
```

## clasp token cap

Capability token operations (delegatable Ed25519 tokens).

Requires the `caps` feature, which is on by default.

### clasp token cap create

Create a new root capability token.

```
clasp token cap create [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-k`, `--key` | required | Path to signing key file |
| `-s`, `--scopes` | required | Scopes (comma-separated, e.g., `"admin:/**"` or `"write[param]:/mixer/**"`) |
| `-e`, `--expires` | `30d` | Expiration duration (e.g., `30d`, `24h`) |
| `--audience` | none | Grant the token to this public key (hex). A relay refuses a granted token; the key's holder delegates tokens from it. Omit for a bearer token, which is presented to a relay and cannot be delegated. |
| `--subject` | none | Identity the token acts for, kept by every token delegated from it. App config write rules check it, and refuse a token without one on the paths they cover. |

The encoded token string (prefixed `cap_`) is printed to stdout.

```bash
clasp token cap create --key root.sk --scopes "admin:/**" --expires 30d
```

### clasp token cap delegate

Delegate (attenuate) a granted capability token to create a child token. The parent must have been created with `--audience` set to your public key.

```
clasp token cap delegate <PARENT_TOKEN> [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-k`, `--key` | required | Your signing key file: the key the parent was granted to |
| `-s`, `--scopes` | required | Child scopes (must be a subset of parent scopes) |
| `-e`, `--expires` | `7d` | Expiration duration (clamped to parent's expiry) |
| `--audience` | none | Grant the child to this public key (hex) so it can delegate further. Omit for a bearer token to present to a relay. |

```bash
clasp token cap delegate "$GRANT" \
  --key my.sk \
  --scopes "write:/lights/**" \
  --expires 7d
```

### clasp token cap inspect

Inspect a capability token (decode without full verification).

```
clasp token cap inspect <TOKEN>
```

Displays version, issuer, audience, subject, scopes, expiration, nonce, chain depth, delegation chain, and signature validity. Links made by clasp 4.5 or earlier are flagged: relays reject them, and the token must be re-issued.

### clasp token cap verify

Verify a capability token against a trust anchor.

```
clasp token cap verify <TOKEN> [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--trust-anchor` | required | Trust anchor public key file or hex string |
| `--max-depth` | `5` | Maximum delegation chain depth |

Exits with code 0 if valid, code 1 if expired/invalid.

```bash
clasp token cap verify "$TOKEN" --trust-anchor root.pub
```

## clasp token entity

Entity token operations (device/user/service identity tokens).

Requires the `registry` feature, which is on by default.

### clasp token entity keygen

Generate a new entity keypair. This does not register the entity in the registry: use the registry API to register the public key after generation.

```
clasp token entity keygen [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-o`, `--out` | stdout | Output key file path |
| `-n`, `--name` | none | Entity name (informational, printed to stderr) |
| `-t`, `--entity-type` | `device` | Entity type: `device`, `user`, `service`, `router` |

```bash
clasp token entity keygen --out sensor.sk --name "temp-sensor-1" --entity-type device
```

### clasp token entity mint

Mint an entity token from a keypair.

```
clasp token entity mint [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `-k`, `--key` | required | Path to signing key file |
| `--audience` | none | The relay the token is for (its `--token-audience`). A relay started with `--token-audience` refuses entity tokens that do not name it. |

The encoded token string (prefixed `ent_`) is printed to stdout.

```bash
clasp token entity mint --key sensor.sk
```

### clasp token entity inspect

Inspect an entity token (decode without full verification).

```
clasp token entity inspect <TOKEN>
```

Displays entity ID, timestamp, signature length, and creation time.

## clasp identity

One Ed25519 key in every form CLASP and its peers use.

### clasp identity generate

```
clasp identity generate [--out <FILE>]
```

Generates a key and prints its EntityId, DID, libp2p PeerID and public key. `--out` writes the signing key to a file, hex-encoded.

### clasp identity show

```
clasp identity show <KEY_FILE>
```

Prints the same forms for an existing signing key file (hex, 32 bytes).

### clasp identity derive-defra

```
clasp identity derive-defra --key <FILE>
```

Derives a secp256k1 key from an Ed25519 signing key file, for DefraDB ACP, and prints it as hex. Only in a CLI built with the `identity-defra` feature, which is off by default; such a build also prints the DefraDB key in `clasp identity show`.

## clasp entity

Reads and writes the relay's entity registry through its admin API, which the relay serves on `--admin-port` (relay built with the `registry` feature).

| Flag | Env | Description |
|------|-----|-------------|
| `--relay` | `CLASP_RELAY_URL` | Admin API URL, for example `http://127.0.0.1:7351` |
| `--token` | `CLASP_ADMIN_TOKEN` | A token with admin scope |

```bash
clasp entity list
clasp entity get <ID>
clasp entity create --name lamp --type device --key lamp.key
```

`create` registers a public key: give the entity's signing key file (`--key`, as `clasp identity generate --out` writes it) or the public key itself (`--public-key`, 64 hex characters). `--type` is `device` (the default), `user`, `service` or `router`.

## clasp journal

Queries the relay's journal through its admin API (`--admin-port`, relay started with `--journal` or `--journal-memory`). Takes `--relay` (`CLASP_RELAY_URL`, required) and `--token` (`CLASP_ADMIN_TOKEN`) as `clasp entity` does.

| Command | Prints |
|---------|--------|
| `clasp journal query <PATTERN> [--from US] [--to US] [--types param,event] [--limit N]` | Entries on a pattern, oldest first; times in microseconds since the epoch; 100 by default, at most 1000 |
| `clasp journal since <SEQ> [--limit N]` | Entries after a sequence number |
| `clasp journal latest` | The latest sequence number |
| `clasp journal snapshot` | The journal's most recent param snapshot |

## clasp crypto

Keys for E2E encryption (ECDH P-256).

| Command | Does |
|---------|------|
| `clasp crypto ecdh-keygen [--out <FILE>]` | Generates a keypair and prints the public key; `--out` writes the private key to a file |
| `clasp crypto fingerprint <KEY>` | The SHA-256 fingerprint of a public key, given as hex or a file path, for comparing keys out of band |

## clasp lens

Checks LensVM WASM modules before a relay loads them with `--lenses` (CLI built with the `lens` feature).

| Command | Does |
|---------|------|
| `clasp lens validate <FILE>` | Loads the module, which needs the exports `alloc` and `transform` |
| `clasp lens info <FILE>` | Its size and whether it has an `inverse` |
| `clasp lens test <FILE> --input '<JSON>' [--params '<JSON>'] [--inverse]` | Runs the transform (or its inverse) on one value and prints the result |

## clasp info

Show version and system information, including platform, architecture, and supported protocols.

```
clasp info
```
