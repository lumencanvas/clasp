# Changelog

All notable changes to CLASP. Each release before 5.0 also has notes on [GitHub Releases](https://github.com/lumencanvas/clasp/releases).

## [Unreleased]

### Added

- Industrial gateways: Mitsubishi MELSEC PLCs (`melsec`), iQ-R, iQ-F (FX5), Q and L, over the MC protocol (SLMP) in 3E or 4E frames, binary or ASCII, over TCP or UDP. Devices as GX Works writes them (`D100`, `X1F`, `ZR1200`, `D100.F`), 32-bit values low word first, strings two characters to a word. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app.
- `melsec`: a new crate for the MC protocol, with an async client, device addresses and a PLC in memory for tests.
- Industrial gateways: Omron PLCs (`fins`), CS1, CJ1, CJ2, CP1, CP2, NJ and NX, over FINS/UDP or FINS/TCP. Addresses as CX-Programmer writes them (`D100`, `W10.03`, `E0_100`, `T5`), one bit of a word written on its own, 32-bit values low word first. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app.
- `fins`: a new crate for FINS, with an async client for FINS/UDP and FINS/TCP, addresses, controller data read and a PLC in memory for tests.
- Industrial gateways: MTConnect machine tools (`mtconnect`), through their agent. Every data item of the agent's devices is learned from its probe, with no list of points; changes are followed through sample requests so none is missed, an agent that restarts is read again, and a condition is its worst level with the controller's code and text. Read only. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app.
- `mtconnect`: a new crate with an async client for an MTConnect agent's probe, current and sample documents, streamed samples (`Client::stream`, the parts of a multipart response, checked against the reference agent 2.8), their device model and observations, and an agent in memory for tests.
- Industrial gateways: OPC UA PubSub subscribers (`opcua-pubsub`). Data sets come as UADP on UDP, from a multicast group joined on every network or sent to this machine, or as UADP or JSON on an MQTT broker. Every field heard is published at `<namespace>/<publisher>/<data set>/<field>` with no list of points, named and typed by the publisher's metadata: asked for over UDP when a writer is new, taken from `ua-metadata` on a broker, or given under `datasets` for publishers that send none (RawData needs it). A bad status keeps the last value, an uncertain one is in doubt, and a data set that falls silent is in doubt until heard again. Sequence numbers count lost and late messages, chunked messages are put back together, and events go out as events. `--browse` and the console listen for a few seconds and list publishers, data sets and fields. Read only. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app.
- `opcua-pubsub`: a new crate for OPC UA PubSub messages (Part 14): UADP network and data set messages with every header, Variant, DataValue and RawData fields, discovery requests and metadata announcements, chunks (`NetworkMessage::split` and a `Reassembler` with limits on size, count, memory and time), and the JSON mapping. Checked byte for byte against the messages of other implementations.
- Industrial gateways: KNX (`knx`), through a KNXnet/IP interface (tunnelling over UDP or TCP) or router (routing), on the `knust` crate. Points are group addresses with their datapoint types as ETS shows them (`1/2/3 9.001`, `1/2/3 DPST-9-1`); the gateway listens to the bus, asks for each value once connected, and writes in the datapoint type. An ETS group address export, in either layout, pastes in as points. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app.
- Industrial gateways: IEC 60870-5-104 outstations (`iec104`), as a controlling station on the `iec60870` crate: substation RTUs and grid gateways by information object address (`4001`, `2/4001`). The gateway asks each station for all its values and its counters once connected, then takes what it sends by itself; each value carries the station's quality (invalid is bad; not topical, substituted, blocked and overflow uncertain). Written points name their command (`5000 single sbo`, `6000 float`), with select before operate, and a station's negative confirmation counts as refused. In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app, with an example outstation to try it on.
- Industrial gateways: CAN buses (`can`), with signals from a DBC file (parsed by the `can-dbc` crate): through an slcan serial adapter (CANable, USBtin, CANUSB and the like), one behind a TCP serial server, or SocketCAN on Linux. With a DBC file and no points every signal is a point; sources are `Message.Signal` or a signal written out as a DBC does (`0x123 8|16@1- (0.1,0)`). Intel and Motorola byte orders, signed and float signals, named values as text, multiplexed signals, and messages gone quiet for three cycle times marked uncertain. A write sends the message once with the message's other signals as last heard. In `clasp bridge`, the bridge service, the relay's bridges, the console (with a DBC file loaded into the form) and the Bridge app (where loading a DBC file fills the points), with a simulated bus to try it on.
- Industrial gateways: J1939 buses (`j1939`), on the CAN gateway: messages matched by parameter group from any node or from one (`EEC1.EngineSpeed from 0`), long messages put back together from the transport protocol by listening, values a node sends as not available or error made bad readings, every node's active and previous trouble codes and lamps (`DM1`, `DM2`), the VIN and each node's NAME (`nodes`), and messages sent only on request asked for every `request_s` (`HOURS.EngineTotalHours from 0 request`). Writes go from the gateway's own address (249 unless `address`). In `clasp bridge`, the bridge service, the relay's bridges, the console and the Bridge app, with a simulated truck bus to try it on. Also: the Bridge app's CAN form no longer shows a poll interval the gateway ignores.
- Industrial gateways: CANopen nodes (`canopen`), on the CAN gateway's adapters, as the network's SDO client with its own SDO, PDO, NMT, heartbeat and emergency handling. Objects by index (`5 6041`, `5 6000.1`) or, with the nodes' EDS files, by name (`5 Statusword`), typed by the point or the EDS file; `5 state` is a node's NMT state from its heartbeat, bad when the heartbeat stops, and `5 emcy` its last emergency. Objects are read with SDO each poll, and those a TPDO carries are taken from the PDO, read with SDO only when it has not come. Writes are SDO downloads, expedited or segmented, with the node's abort reason when it refuses, and a write to a node's state is an NMT command. `start` makes the gateway the NMT master for the points' nodes, `sync_ms` a SYNC producer. Browsing lists the nodes that answer (asked eight at a time) with their names and device profiles, and a node's state, identity and objects with their values. In `clasp bridge`, the bridge service, the relay's bridges, the console (with hints) and the Bridge app (the CAN bus's adapters and bit rates, an EDS file, start and SYNC). `examples/canopen_sim.rs` is an I/O module and a drive behind an slcan adapter on TCP.
- Industrial gateways: wired M-Bus meters (`mbus`), read only, through a level converter on a serial port or an M-Bus gateway on TCP, on the mbus-kit crate. A meter by primary address (`5`) or by the identification number printed on it (`12345678`); its records by the words of their quantity (`5 energy`, `12345678 volume storage 1`, `5 power maximum`), by position (`5 record 3`), or the meter's `status` and `meter` as maps. Every telegram of a meter is read at each poll, once a minute unless `interval_ms` says. Each quantity comes in one unit (kWh, m³, kW, °C and so on), or in the point's unit of the same quantity. A meter reporting an error gives uncertain values; a record it flags, invalid BCD or an unset date is bad. Browse searches the bus by secondary address in steps that fit a look's 30 s (Search on goes further) and lists a meter's records with their sources and values. In `clasp bridge` (`--browse search`), the bridge service, the relay's bridges, the console and the Bridge app, with a simulated bus of four meters to try it on.
- CLASP Console: pages are grouped by what people come to do, with search across them, the real logo, and only the pages that the person's role and the host's features allow. A new relay shows a day zero page: where clients reach it, whether sign-in and storage are on, and what to do next. Connect something gives code for JavaScript, Python, Rust and the CLI with this relay's address filled in.
- CLASP Console: the Overview charts messages in and out over the last hour, day or week (sampled every 5 seconds, kept at three resolutions), says what needs attention (a nearly full relay, a client falling behind, drops, CPU), how clients connect, how much room is left, and the recent changes people made.
- CLASP Console: Clients shows each client's message rates and queue, sorts by busiest or fullest queue, exports CSV, and links to a tap of what one client writes. Address space shows a value's history while open, who listens to it, who may change it (scopes and rules), and the writer of the current value; a value is cleared by setting null, as the protocol has no delete.
- CLASP Console: the tap names who wrote each value and saves a capture as JSON Lines. Operators can set a value (optionally only at a revision) or publish an event, with the same thing shown as code. Check as asks whether a connected client may read, set or publish an address, which scope decides, and, given a value, whether the app's write rules let it through.
- CLASP Console: Access makes keys for clients (`ckey_` tokens with scopes and an expiry, shown once and stored only as a hash), lists them, and revokes one, which also disconnects the clients holding it. The relay checks these keys beside its other tokens when sign-in is on. Only console admins may make a key with an admin scope.
- CLASP Console: Automations lists the relay's rules in plain words with how often each fired, turns them on and off, and adds, edits and removes them with a form or as JSON. Changes are live at once and written to the `--rules` file. A patch (this control drives that address, shaped like this) can learn its addresses by moving the control. The lenses the relay loaded are listed with their patterns.
- CLASP Console: Settings changes any of the relay's settings. The relay checks a change with its own parser and startup checks, and whether the ports it would newly use are free, then restarts in place on it, keeping people signed in. A change it does not start on goes back by itself, and a change to the console's own flags goes back unless kept within two minutes. Settings set in the console are kept in its data folder and put over the command line at each start; `--console-safe-mode` starts on the command line alone. The page also writes the setup out as a command line, a docker compose service and a systemd unit. A chip in the top bar says, on every page, when a change waits for a restart or must be kept, or when the relay runs in safe mode; the log level shows as a setting that changes without a restart.
- Relay: runs protocol bridges itself, for a relay on the lighting network or with the USB DMX interface plugged in. The new `bridges` feature (in `full`) has OSC, Art-Net, sACN, DMX, MQTT, WebSocket, HTTP and Socket.IO; `bridges-midi` adds MIDI. Bridges are kept in `--bridges <file>`, or with the console on in `bridges.json` in its data folder. Each bridge is a client of the relay over a connection inside the process, with a token of its own for its namespace when the relay checks tokens. A bridge that fails to start is tried again after a wait that doubles up to a minute; the relay stops its bridges first on the way out, so their ports and devices are free. See [Run by the Relay](docs/protocols/README.md#run-by-the-relay).
- CLASP Console: a Bridges page lists the bridges the relay runs: whether each runs or is trying again and why, what it opens on the machine (the port it listens on and whether on every interface, what it connects to, the serial or MIDI port it holds, where it sends), messages in and out, and links to watch its namespace. Admins add, change, turn off and on, and remove bridges, picking serial and MIDI ports from those on the machine (USB ones first, with what they are); the form says what a bridge would open, and whether its port is taken now, before it is saved. Operators restart a bridge. A bridge's password or token is never sent to the page.
- CLASP Console: Ways in lists each door into the relay, where it listens, who can reach it, what it asks for and how many clients use it now, and warns of a door open to every network that asks for nothing. Where does it land turns an MQTT topic, OSC path, or DMX universe and channel, as it comes in through a door or a bridge, into the CLASP address it becomes, with the value held there and who may change it.
- CLASP Console: History, on a relay with a journal, searches past writes and events by address pattern, writer, kind and time, newest first, and saves them as JSON Lines. Go back in time shows the values under a pattern as they were at a moment beside their values now, and operators put chosen ones back as ordinary, audited sets.
- CLASP Console: Cluster shows this pod's NATS connection, what it lost, the other pods it hears and the cluster settings; on a relay on its own, when to run a cluster. A sizing helper names the smallest server for the clients and messages expected, from the measured runs. Federation shows a leaf's link to its hub (connected, trying again with why, or stopped, and what it received) and the sites linked to a hub, and links a site with a key for its namespaces and the command its relay starts with.
- CLASP Console: Diagnostics checks the relay's health and says what to do about each problem: listeners that do not answer, doors open without a token, a console on plain HTTP across the network, the certificate's end date, folders it cannot write or disks nearly full, a log falling behind, clients falling behind, sign-ins refused, the cluster bus and the federation link. It lists the clients falling behind with what they lost by signal type, what clients are told no by error code over the last hour, day or week with the clients and refused sign-ins behind it, the warnings the relay logged lately (secrets taken out), and the raw metrics. Operators change the log level until the next restart and download a support bundle, one JSON file with all of it and the settings, secrets hidden.
- CLASP Console: keys for scripts. An admin makes a `clasp_ck_` key on People with a role and a life; a script sends it as `Authorization: Bearer` to call the console's API as that role would, without a cookie. Keys are shown once, stored as hashes with their last use, never manage people or keys, and are revoked with the person who made them. The tap's code samples add the same call as curl.
- CLASP Console: the audit log filters by person, action, time and text, says how many entries match, and saves the matching entries as JSON Lines with their hashes (`GET /api/audit/export`). Recent changes and the log say each action in words.
- CLASP Console: a developer role for people who work on one application. An admin gives them namespaces such as `/myapp`; inside those they see, tap, set and publish, make client keys that read or write, and change rules, and the relay refuses them everything outside. Shown on People, under the person's name, and as the default pattern on the tap, History and Access.
- CLASP Console: App rules shows the relay's app config in words (the scopes each user's token gets, the write rules and their checks, what each client sees and which fields are taken out, the sign-in limits), tries a write as a user against the values held now with the scope that allows it and each check's verdict, and lets an admin check and save a new app config, used from the next start.
- Relay: `RelayConfig::app_config_path` keeps the file the app config came from; `AppConfig::explain` decides a write check by check, as the write validator does, naming the state each check read; the app config types are `Serialize`.
- `clasp-router`: `RouterAdmin::value` reads the value held at one address.
- Industrial gateways: a PLC, meter or drive becomes params under one namespace, each point polled, sent when it changes (with a deadband), and announced with its type, unit, range and access. Modbus TCP (and RTU frames over TCP) and Modbus RTU on a serial port come first: `clasp bridge -b modbus` and `-b modbus-rtu`, a relay's `bridges` feature, and the Bridge app's service run them. Writes reach a device only for points marked writable, on a device with `writes` turned on, armed first where a point asks for it, and within the point's range; anything else is refused and the device's value put back. Values the router held before a restart are corrected from the device, never written to it. `<namespace>/_status` says whether the device answers, and `_quality/<point>` why a point is bad. See [Industrial Gateways](docs/protocols/industrial.md) and [Modbus](docs/protocols/modbus.md).
- CLASP Console: the Bridges page adds Modbus gateways, with their points as a table that pastes in a CSV tag list or loads a file, downloads the points as CSV, and marks a point the check refuses.
- New crate `clasp-industrial`: the gateways, a `Driver` trait a protocol fills in (its memory areas and how to move bytes) with planning, decoding, polling, writes and status shared, data types with byte orders, scaling and BCD, points from JSON or CSV, and a Modbus driver on `tokio-modbus` (features `modbus`, the default, and `modbus-rtu`). `examples/modbus_sim.rs` is a Modbus device to try it on.
- Industrial gateways: OPC UA. `clasp bridge -b opcua`, a relay's `bridges` feature and the Bridge app's service read an OPC UA server's nodes by node id (or by namespace URI, `nsu=`, looked up at each connect) through one subscription per poll group, keep the server's types, and pass uncertain statuses on in `_quality/<point>`. Writes go as the node's own data type. Security policies Basic256Sha256, Aes128Sha256RsaOaep and Aes256Sha256RsaPss with Sign or SignAndEncrypt, user name and password, and a server certificate trusted on first use (pinned after), from a list, or always. Without security nothing is written to disk. Built on `async-opcua`, in pure Rust. See [OPC UA](docs/protocols/opcua.md).
- CLASP Console: the Bridges page adds OPC UA gateways. The points table takes node ids and leaves out byte order and string length, and a bridge's card says where it keeps its certificates.
- `clasp-industrial`: the `opcua` feature (default off) and `examples/opcua_sim.rs`, an OPC UA server to try it on. `clasp-bridge-host`: the `opcua` feature, and `Reach::files`, the folder a bridge writes to on the host.
- Industrial gateways: looking through an OPC UA server for points. The console's **Browse the server** and `clasp bridge --browse [NODE]` show the folders, objects and variables under a node, each variable with its type, value now, unit and range (from EngineeringUnits and EURange) and access; picked variables become points with that unit and range, by namespace URI. `--as-csv` prints them as a points CSV. `clasp_industrial::browse` and `points_csv`, `clasp_bridge_host::browse` (and `ProtocolInfo::browses`), and the console's `POST /api/bridge-browse` (admins). See [Finding Points](docs/protocols/opcua.md#finding-points).
- Industrial gateways: an OPC UA server keeps each point's deadband, so changes smaller than it are not sent at all.
- Industrial gateways: Sparkplug B. `clasp bridge -b sparkplug`, a relay's `bridges` feature, the console's Bridges page and the Bridge app's service run a Sparkplug host application on an MQTT broker: every metric of every edge node and device becomes a param under `<namespace>/<group>/<node>[/<device>]/<metric>`, announced with its type, unit, range and description from the birth. A death or a lost broker marks the metrics `offline` in `_quality`, and a Quality property that is bad, uncertain or stale is said there too. A node seen without its birth is asked to rebirth. Writes, when on, go as NCMD or DCMD with the birth's alias and type; refused writes, and writes the node does not answer within 5 seconds, put the value back. MQTT 3.1.1, so Ignition's MQTT Distributor works. Built on `srad`. See [Sparkplug B](docs/protocols/sparkplug.md).
- Industrial gateways: a Sparkplug B edge node. `clasp bridge -b sparkplug-edge` and a relay's or the Bridge app service's bridges publish the params under a namespace (`/edge`) as the metrics of one edge node, for Ignition or another SCADA host: born with types from their values (which only widen), born again when params are added, sent as DATA when they change. With `writes` on, a host's commands set the params; without, the metrics are born read only. See [Edge Node](docs/protocols/sparkplug.md#edge-node).
- `clasp-industrial`: the `sparkplug` feature (default off; both Sparkplug bridges, `SparkplugHost` and `SparkplugEdge`), `clasp_industrial::sparkplug::mqtt` (srad's transport on rumqttc's MQTT 3.1.1 client), and `examples/sparkplug_sim.rs`, an edge node with a broker of its own to try it on. `clasp-bridge-host`: the `sparkplug` feature. `clasp-bridge`: `mqtt::tls_transport_for` and `mqtt::broker_problem` are public.
- Industrial gateways: an OPC UA server. `clasp bridge -b opcua-server`, a relay's `bridges` feature, the console's Bridges page and the bridge service serve the params under a namespace (`/plant`) as OPC UA variables, for SCADA, HMIs and historians to browse, read and subscribe to; with `writes` on, a client's write goes to the router as a SET. Numbers are Doubles so a type never changes under a client, and maps are JSON text. A gateway's quality beside the params becomes their status codes, so a PLC read through CLASP is served as Bad, Uncertain, or its last usable value while the gateway is down. Security `none`, or `encrypt` (Basic256Sha256 and Aes256Sha256RsaPss) with one user; clients' certificates trusted from a folder or all. It listens on `127.0.0.1:4840` unless given an address, and says its status at `<namespace>/_opcua-server/<id>/_status`, apart from a gateway's. The `opcua-server` feature of `clasp-industrial` and `clasp-bridge-host`. See [Serving the Router](docs/protocols/opcua.md#serving-the-router).
- Industrial gateways: Beckhoff TwinCAT over ADS. `clasp bridge -b ads`, a relay's `bridges` feature, the console's Bridges page and the Bridge app's service read TwinCAT 2 and TwinCAT 3 PLCs' symbols by name (members, elements, whole arrays of numbers, STRING and WSTRING), typed by the PLC, or an index group and offset with a type. TwinCAT takes one ADS connection from a computer, so every gateway in a host to one PLC shares one; a check before connecting says plainly when the PLC has no route for this computer, a NetId or AMS port is wrong, or the address is not ADS, and a gateway on the PLC's own computer needs no route. Each poll group is one sum read with the symbol version first, so a download or online change looks the symbols up again, and a write goes by a handle for the symbol's name, so it never lands where a symbol was before a download. Browsing lists programs, global lists, members and elements with values. The `ads` feature of `clasp-industrial` (on the `ads` crate) and `clasp-bridge-host`, and `examples/ads_sim.rs`. See [Beckhoff TwinCAT (ADS)](docs/protocols/ads.md).
- MQTT profiles: the Zigbee, Z-Wave and LoRaWAN devices that other software puts on a broker, as params with no point list. `zigbee2mqtt` reads Zigbee2MQTT's device list for each device's types, units and ranges (groups too, with the settable properties their members share), takes a button's `action` as an event, marks a device offline by its availability, and writes in the device's own terms through `/set`; mains devices not heard from are asked for their state once. `zwave-js-ui` asks Z-Wave JS UI's MQTT API for its nodes, reads values from ValueID or named topics in any payload type, marks dead nodes offline, and writes through `writeValue`, whose answer says whether the node took it. `chirpstack` and `ttn` (The Things Stack, The Things Network's included) set each uplink's decoded fields beside the radio's view under `lorawan/`, mark a device uncertain after `stale_minutes` without an uplink, and queue a downlink for a write of `lorawan/downlink`. Writes are off until turned on; a refused write, or one the device does not answer within 10 seconds, puts the value back, and `_status` counts devices and those offline. In `clasp bridge`, a relay's `bridges` feature, the console's Bridges page, and the Bridge app as a new **Zigbee, Z-Wave or LoRaWAN** tile that counts devices on the card. The `mqtt-profiles` feature of `clasp-industrial` and `clasp-bridge-host`, and `examples/zigbee2mqtt_sim.rs`. See [Zigbee2MQTT](docs/protocols/zigbee2mqtt.md), [Z-Wave JS UI](docs/protocols/zwave-js-ui.md) and [LoRaWAN](docs/protocols/lorawan.md).
- Industrial gateways: Siemens S7. `clasp bridge -b s7`, a relay's `bridges` feature, the console's Bridges page and the Bridge app's service read and write S7-300, S7-400, S7-1200, S7-1500 and LOGO! PLCs over S7comm (PUT/GET, port 102): data blocks, flags, inputs, outputs, peripheral inputs and outputs, timers and counters, by their STEP 7 addresses (`DB1.DBD4`, `M0.1`, `%IW2`, English or German). Points next to each other are read as one block and several blocks go in one request, as the PDU size the PLC agreed allows; a block the PLC refuses is split so only its bad points are marked. S7 STRINGs are read and written with their length bytes. A refused connection, PUT/GET not permitted and an optimized data block each say what to change on the PLC. `examples/s7_sim.rs` is a PLC to try it on. See [Siemens S7](docs/protocols/s7.md).
- New crate `s7comm`: an async S7comm client on tokio (rack and slot or TSAPs, PDU negotiation, reads and writes of any size split to fit the PDU, many items in one request with each item's result apart, bits, timers and counters, STEP 7 address parsing) with errors that name the PLC setting at fault, and with the `server` feature a PLC in memory to test against. No unsafe code and no C library.
- Industrial gateways: a PLC tag table exported from TIA Portal (Name, Data Type, Logical Address, Comment, in English or German), saved as CSV or pasted from a spreadsheet, reads as points on the console's **Paste CSV** and in `points_csv`; names get underscores where an address cannot hold their characters, and S7 types become the gateway's (`Int` is `int16`, `String[20]` a string of 20). Points CSV may be tab separated.
- Industrial gateways: `int8` and `uint8` types (also `sint`, `usint` and `byte`), as OPC UA SByte and Byte. A Modbus point refuses them.
- Industrial gateways: Allen-Bradley Logix. `clasp bridge -b logix`, a relay's `bridges` feature, the console's Bridges page and the Bridge app's service read and write the tags of ControlLogix, CompactLogix, GuardLogix and Micro800 controllers over EtherNet/IP (port 44818), by name as Studio 5000 writes them: controller and program tags, structure members, array elements and bits of integers. The controller types each tag, so a point's type is optional; STRINGs are text. A controller behind an EtherNet/IP module is reached by its `slot`, or by a `route` through several modules, and a Micro800 with `route` `direct`. Each poll group is read in as few Multiple Service Packets as fit, over a large CIP connection where the controller takes one, and a tag the controller refuses is bad alone; a write goes in the tag's own type, and a bit with a read-modify-write so the other bits keep their values. `clasp bridge --browse` and the console's **Browse the controller** list tags, programs, members and elements with their values. `examples/logix_sim.rs` is a CompactLogix to try it on. Tested so far against the controller in memory only. See [Allen-Bradley Logix](docs/protocols/logix.md).
- Industrial gateways: BACnet/IP. `clasp bridge -b bacnet`, a relay's `bridges` feature, the console's Bridges page and the Bridge app read and command the objects of building controllers, air handlers, VAV boxes and meters over BACnet/IP (UDP port 47808), as building tools write them (`AV3`, `analog-value:3`, `BO1.priority-array[8]`). Each poll group goes in ReadPropertyMultiple requests, falling back to one property at a time; with `cov` on, the device sends changes of value instead, a subscription it refuses at renewal marks those points bad until it takes one again, and the device is checked every 10 seconds between renewals. A present value is commanded at `priority` (16 when left out), and a null write relinquishes it. Status_Flags give each present value its quality: a fault is bad, out of service or overridden is uncertain. `clasp bridge --browse`, the console's **Browse the device** and the Bridge app's **Browse** list objects with their names, values, units and ranges. MS/TP devices behind a router are not reached yet. `examples/bacnet_sim.rs` is an air handler to try it on. Tested so far against a simulated device only. See [BACnet/IP](docs/protocols/bacnet.md).
- Industrial gateways: `_status` counts points whose values are published but in doubt (OPC UA uncertain, a BACnet object out of service or overridden) in `uncertain` and names them in `doubtful`, apart from `bad`, the points not read. The Bridge app shows such a value underlined, with the reason on hover, instead of "not read".
- New crate `enip`: an async EtherNet/IP client for Logix controllers on tokio: tag reads and writes by name (atomic types, strings, structures, arrays, bits), many tags in Multiple Service Packets with each one's result apart, values of any size in fragments, routes through modules, connected messaging that falls back from a large connection to a small one to none, the tag list, program tags and structure templates, and errors that say what to check. With the `server` feature, a Logix controller in memory to test against. No unsafe code and no C library.
- Industrial gateways: a Studio 5000 tag export (Logix Designer's CSV of a project's tags) reads as points on the console's **Paste CSV** and in `points_csv`: each tag of a value, and each alias, becomes a point named after it, a program's tag with the program's name in front, with its type and description. Structures, arrays and tags whose External Access is None are left out. `clasp_industrial::studio` reads it.
- `clasp-industrial`: a `Memory` area may be write only (`AreaInfo::readable`), a protocol's default type comes from the source (`Memory::default_kind`), `Memory::read_many` reads several blocks in one request, and `size`, `decode` and `encode` let a protocol lay out a type its own way (an S7 STRING). `clasp_industrial::tia` reads tag tables.
- `clasp-bridge-host`: `namespace_taken`. A relay refuses to save an industrial gateway in a namespace another running gateway has (each would overwrite the other's status, and points at the same address would take each other's values as writes), naming that bridge, and the console's check says so as the form is filled in.
- `clasp bridge`: an option value starting with `@` is read from the file it names (`-o points=@points.json`); `@@` starts a value that begins with `@`.
- `clasp-client`: `subscribe_changes` sends the values a subscription delivers on start and on reconnect to a callback of their own, apart from new changes; `announce` sends an ANNOUNCE of signal definitions.
- `clasp-bridge`: `Bridge::sends_held_values`. A bridge that keeps state of its own returns false, and gets the router's held values as `Message::Snapshot` instead of as SETs to send out.
- `clasp-bridge-host`: `create_bridge` and `protocol_names` build industrial protocols from `clasp-industrial` (features `modbus`, `modbus-rtu`) and the rest from `clasp-bridge`. A bridge's ANNOUNCE reaches the router, and held values go apart to a bridge that asks for them so.
- `clasp-router`: every ERROR the router answers a client with is counted by code (`RouterAdmin::refusals`) and on the session (`SessionInfo::refused`, `last_refusal`); `RouterAdmin::refused_hellos` keeps the newest 50 refused handshakes with the name the client gave and where it came from. `SessionInfo::drops` splits dropped messages by signal type.
- `clasp-router`: `RouterAdmin::cluster` gives this pod's bus connection and the other pods it hears; `RouterAdmin::federation_peers` lists the federation peers connected.
- New crate `clasp-bridge-host`: the loop that joins a bridge to a router client (moved from `clasp-cli`), and `Host`, which runs a set of bridges with restarts and backoff, applies a changed set by restarting only what changed, and reports each bridge's status, counts and what it opens. `BridgeTokens` gives each hosted bridge a token for its namespace only.
- `clasp-router`: `Router::connect_local` opens a session over an in-process channel, held to the same limits as a network client, and `Router::serving` says whether it accepts connections.
- `clasp-client`: a `Dialer`, given with `ClaspBuilder::dialer`, opens the client's transport, and opens it again on each reconnect, so a client can use a transport the URL does not name.
- `clasp-transport`: `channel_pair`, an in-process transport with the same send limits as the network ones.
- `clasp-bridge`: `DmxBridge::describe_ports` lists serial ports with USB ones first and what each USB device says it is; on macOS each port once, as its `cu.` path.
- `clasp-console`: `HostConfig`, given with `Console::use_config`, lets a host offer its settings for change from the console. `HostBridges`, given with `Console::use_bridges`, lets a host offer the bridges it runs. `HostHistory`, given with `Console::use_history`, lets a host offer its record of past writes. `HostFederation`, given with `Console::use_federation`, lets a federation leaf show its link. `HostDiagnostics`, given with `Console::use_diagnostics`, adds a host's own health checks, log level, metrics and recent warnings; `diagnostics_host::folder_checks` checks that a folder can be written and has room.
- `clasp-rules`: `render_rules_file` and `render_rule` write rules in the documented file format, so a program that edits rules keeps the file readable. `RulesEngine::firings` says how often a rule fired and when it last did.
- `clasp-router`: `RouterAdmin` gains per-client message counters and queue depth, who listens to and may write an address, subscription patterns, the writer of a value, a conditional set, publish, check as (with the write rules), disconnecting the holders of a token, and live rule editing.
- Bridge app: PLCs and industrial gear. **Add input** or **Add output**, then **PLC or industrial gear**, asks what the device is (Siemens S7, Allen-Bradley Logix, Modbus on the network or a serial line, OPC UA, BACnet, Sparkplug B) and runs it as a gateway in the app's bridge service. Points are typed in, pasted as CSV (TIA Portal and Studio 5000 tag exports read as they are), or picked by browsing an OPC UA server, a Logix controller or a BACnet device through the service's new `browse` request; each point becomes a jack with its range and unit. Writes stay off until turned on, and then reach only points made writable. The card shows the gateway's state, points the device refused with the reason, and refused writes. A device opened from a patch file always has its writes off, its password is never saved in the file, and values the Studio held from before a restart are never written to it, by a cable either. A patch file's cables and routes that would write to a device the file did not bring come in bypassed, and two gateways never share a namespace. See [The Bridge App](docs/getting-started/bridge-app.md#plcs-and-industrial-gear).
- Beckhoff TwinCAT (ADS): `notify` has the PLC send each point when it changes, as a device notification, looking every poll group interval, so a poll reads only the symbol version and the points left out. A symbol's notification goes by a handle for its name, so after a download it sends nothing until the next poll sees the new version and adds them again; a new connection adds them again too. They are added and deleted with sum requests, and a PLC without them is read as before. On one connection the first runtime to ask has the notifications, and a gateway to another runtime on that PLC reads. The console's ADS options and the Bridge app's **Changes as they happen** switch turn it on. See [Changes as They Happen](docs/protocols/ads.md#changes-as-they-happen).
- MTConnect: `stream` has the agent send what changed as it changes, on one request, at most every `interval_ms`, with a heartbeat when nothing does; an agent that answers with one document is asked every interval as before, and an overrun or restart starts the stream again from the current state or the probe. The console's MTConnect options and the Bridge app's **Changes as they happen** switch turn it on. See [MTConnect](docs/protocols/mtconnect.md#options).

### Fixed

- BACnet: with changes of value on, a point of an object other than analog, binary or multistate was judged by its Status_Flags, though the same point polled is not. Both now judge only those objects' present values.
- `clasp server` said it started a CLASP server, and in WebSocket mode CLASP over WebSocket, though it is a debug listener and its WebSocket mode takes the WebSocket bridge's JSON, which CLASP clients do not speak. Its help and banner now say so, and point to `clasp-relay` for a router.
- The console's Overview counted bridges by their transport, as `other` for those a relay runs, because no bridge said it was one. A relay's hosted bridges, `clasp bridge` and the Bridge app's connections now send the HELLO feature `bridge`, so they are counted as Bridges.
- `clasp bridge`: a `password` or `token` of digits only (`-o password=123456`) is text. It was taken as a number, which a bridge refuses.
- Relay: builds with the console but without WebSocket (`--no-default-features --features console,mqtt-server`, an MQTT-only relay with a console). The console turned on the router's WebSocket support, which the relay then left unset.
- `clasp-federation`: a link reports `LinkEvent::Connected` when the hub's WELCOME arrives. It came only after a snapshot sync, which a relay hub sends only when asked and the relay's leaf never asks for, so a working link never said it was connected.
- `clasp-bridge`: stopping an OSC or Art-Net bridge frees its port at once. Its receiving task held the socket after `stop`, so starting a bridge on the same port again failed until the task noticed.
- `clasp-rules`: a clamp with its minimum over its maximum no longer panics, which took down the connection of the client whose write fired the rule and stopped the rule for good; the rules file now refuses such a clamp. A cooldown too long to hold is refused instead of panicking.
- `clasp-bridge`: the MQTT bridge takes and sends messages up to 16 MiB. It took at most 10 KiB (its MQTT library's default), and a bigger message dropped its connection; a retained one did so again at every reconnect.
- `clasp-router`: stopping the router now ends its MQTT connections and OSC sessions, as it does WebSocket and QUIC ones. Before, a graceful shutdown with an MQTT client connected, or an OSC sender heard from in the last 30 seconds, waited out its whole drain timeout, and `serve_all` did not return.

### Changed

- Industrial gateways: a gateway that does not poll (a Sparkplug host or edge node, the OPC UA server, the MQTT profiles) leaves `polls`, `poll_ms` and `overruns` out of its `_status`, where they were always 0.
- Industrial gateways: a `float32` reads as its shortest decimal, so 22.1 on the device is 22.1 on the router, not 22.100000381469727.
- Industrial gateways: a `string` point needs a `length` only on register devices such as Modbus.
- Industrial gateways: a refused write's value goes back at once, then at most once a second for that point, the last of a burst when the second is over and said once with how many were refused; a refused write of the value the device has puts nothing back. Two gateways with a point at one address, or a broker sending a topic back, refused each other's values as fast as the router delivered them.
- Bridge service: the `industrial` feature carries the industrial gateways; `modbus`, `modbus-rtu`, `opcua`, `s7`, `logix`, `bacnet` and `sparkplug` each turn it on, and `modbus-rtu`, `opcua`, `s7`, `logix`, `bacnet` and `sparkplug` are on by default.
- Relay: interval rules run from the rules engine as it is now, checked every second, so an interval rule added, changed, turned off or removed while the relay runs takes effect without a restart. A rule that falls behind carries on from now instead of firing a burst.

## [5.1.0] - 2026-12-25

### Added

- Relay: `--announce` puts the relay on the local network over mDNS as `_clasp._tcp`, as the router does, so apps that browse for it find it. It needs the new `announce` feature, which is off by default.
- `clasp-core`: `Address` implements `FromStr`, so `"/a/b".parse::<Address>()` works. The `TryFrom` impls stay.
- CLASP Console: a web UI served by the relay or router with `--console`. It lists clients with their scopes and subscriptions and can disconnect them, shows and sets the values held, taps live signals, and shows the listeners, features and settings in effect. There is no default password: the first admin is made through a one-time setup link or a password file. People have viewer, operator or admin roles, and every change goes to a hash-chained audit log. It listens on 127.0.0.1:7380 by default. Sign-in attempts are limited per address (IPv6 per /64) before any password is checked, and passwords are checked two at a time; behind a reverse proxy on the same machine, `--console-trust-proxy` tells people apart by `X-Forwarded-For`. `--console-reset-password` refuses while a console holds the data folder. See [Console](docs/deployment/console.md).
- New crates `clasp-console` and `clasp-console-assets`; the relay's `console` feature is on by default.
- `clasp-router`: `Router::admin()` returns a `RouterAdmin` for consoles and tools: list sessions and subscriptions, page through params, set a value, close a session with a reason (error 503), and open a tap. `Session::peer()` gives a session's transport and remote address.
- Bridge app: a new patchbay. What sends sits on the left, what receives on the right, and a cable between two jacks carries a signal, with range, feel, smoothing, flip, switch and limit set in an inspector that shows the curve and live values. Devices are added by what they are (a controller, a tablet, a lighting desk, lights, a sensor) rather than by protocol, and their controls are learned by moving them. It also has recipes, built in test signals, a Studio (the app's own router) that can ask for a join code or join a router elsewhere, patch files without secrets, undo and redo, Simple and Pro modes, and day and night skins. Pro keeps the pattern routes, rules, access, send, monitor, logs and export pages. Connections and routes saved by 5.0.0 carry over: connections show up as devices, routes under Pro, Routes. See [The Bridge App](docs/getting-started/bridge-app.md).
- Bridge app: the Studio runs on the CLASP relay, which the app now bundles, so the Studio sheet has the relay's options in plain words: rules, access settings with sign-up and guests, MQTT and OSC doors for gear, memory (values that stay or are forgotten, a snapshot across restarts, a journal on disk or in DefraDB), limits, QUIC, the CLASP Console with its first-admin link, joining a hub, and health and metrics. A build without the relay runs the Studio on the router, as before.
- Bridge app: the Rules page writes and reads the relay's rules file (ids, `above` and `below` levels, cooldown in seconds, value transforms), and the Access page keeps the relay's app config itself, with the relay's nine write checks. Before, both exported files the relay refused or ignored. Access settings saved by 5.0.0 move over, with `{user_id}` written as the relay's `{userId}`; checks the relay never had are left out and named on the page. Settings the relay would refuse (a check missing a field, an empty pattern, a fractional limit) are listed, and the Studio is not restarted on them.
- Bridge app: the DefraDB page keeps snapshots of the setup (the patch without secrets, the rules, the access settings) in a DefraDB node, lists the ones on it, peers' included, and opens them, and can keep the Studio's journal there. Its Export and Import buttons moved nothing before. A snapshot or patch file can add devices only, never a router, and only with the settings a device has.
- Bridge app: the command line export prints the relay command the Studio runs, with a line for each file it reads, and the docker file mounts them.
- Bridge app: a device that is not working says why and what to try; setup sheets show the address other gear should send to; a device shows on the side it was added to; the app keeps running in the tray or menu bar with the window closed, and can open at login.
- Bridge app: the Routes, Send, Monitor and Logs pages and the route and export sheets take the patchbay's look. Send puts a value on the Studio or straight out of a device and says how each device is doing; Logs shows each Studio line with its level and the Studio's name, without colour codes.

### Changed

- `clasp-bridge`: OSC numbers go out as 32-bit `i` and `f`, which every OSC app reads; only an integer too large for 32 bits goes out as `h`. Resolume ignored the 64-bit `d` floats sent before. A float keeps about 7 significant digits, so values that need more lose precision on the way out.

### Fixed

- `clasp-discovery`: `ServiceAdvertiser` announces its service with this machine's addresses. It announced nothing and answered no query, so `clasp-router --announce` could not be found.
- `clasp-bridge`: an MQTT bridge that cannot reach its broker says so, once, and the Bridge app shows it, rather than showing the device as working. A broker that refuses the user name or password says that, and the retries every 5 seconds no longer log an error each.
- `clasp-router`: `serve_all` returns the first listener's error once its listeners have stopped. A relay whose port was taken logged the error and exited with code 0, as if it had been stopped.
- Bridge app: editing a running router restarts it with the new settings (it kept the old ones). Expression transforms run (the page's content policy blocked them; expressions now go through a small arithmetic parser). An Art-Net output on port 0 sends from a free port, so a desk input can keep 6454 on the same computer. Values keep flowing while the window is hidden.
- Bridge app: the Studio's code and an HTTP device's token are masked on screen. A Studio restart or window reload no longer stacks up cable error toasts; a problem shows when it lasts 3 seconds. The Monitor's level bars match their values.
- Bridge app: a Studio whose port another program holds says the port is taken, rather than showing as running. In a narrow window, cables to rows scrolled out of view stay inside the rails and the bars keep to one line.
- Bridge app: a lighting desk sending whole universes no longer freezes the window (it fell to 11 frames a second and stayed busy after the desk stopped): signals reach the window in batches, with every event and every on or off kept. A router saved without a type takes its devices again. The MIDI sheet no longer offers a System Default port the bridge could not open.
- Bridge app: the Studio's MQTT and OSC doors say what to set on a board or tablet, and that only this computer can reach them until other computers may join. A device on both rails says so.
- Bridge app: a Studio left running by a crash or a force quit is stopped at the next launch (it held the port, and the new Studio could not start); a kill or Ctrl+C quits the way the menu does. Joining a Studio elsewhere says when it asks for a code, did not take it, or does not answer, and a failed join leaves no extra router behind. The PLC card says what works today: a gateway that speaks plain MQTT.
- Bridge app: on Windows the bridge service is found (its path had no `.exe`, so no device could start). MIDI ports are listed on every platform, by the bridge service with the library that opens them; the lists were empty on macOS and Windows.
- Bridge app: quitting gives the Studio time to write its state (it was killed after half a second) and stops the bridge service, which was left running. A second launch shows the window already open instead of starting a second Studio on the same port. Two starts of one Studio at once no longer leave a relay running untracked, and a Studio that stops while starting shows the relay's own error.
- Bridge app: a router saved with a token file keeps its code when the Studio sheet is saved, and one saved with a rendezvous port starts without it, saying so in its log. A Studio door (MQTT, OSC, QUIC, sign-in, console, health, metrics) whose port another program holds is named before the start; the relay ran on without the door. A Studio name or path that starts with `-` is no longer read as a relay flag.
- Bridge app: a cable whose expression does not compile, or whose value comes out not a number, sends nothing and no longer stops the routes after it or sticks to the values after it. A rule's threshold is written as the relay runs it (true over, false under). Removing routers from before moves their devices to the Studio first.
- Release workflow: the macOS ZIPs of the Bridge app are attached to releases. 5.0.0 shipped without them; its DMGs are complete.

## [5.0.0] - 2026-12-24

Rust crates and `clasp-relay` 5.0.0, `@clasp-to/core` 4.4.0, `@clasp-to/crypto` 5.0.0, `@clasp-to/sdk` 5.0.0, `@clasp-to/relay` 0.2.0, Python 4.3.0, Arduino library 1.2.0. Minimum Rust 1.89.

The wire protocol stays compatible with 4.5 in both directions, except E2E encryption (wire v2). What an existing app or deployment has to change is in [Upgrading to 5.0](docs/reference/upgrading-to-5.0.md).

### Security

- Chat app: logging out revokes the token on the relay (`/auth/logout`); before, it stayed valid until it expired.
- Chat config: only a room listing's creator may change or delete it (`/chat/registry/rooms/{roomId}` and `/chat/registry/ns/...`); any user could before. App configs gain the lookup `{address}` (the address being written) and `allow_null` on `value_field_equals_session`.
- Read scopes and the app config's visibility and redaction rules now apply to every frame a session is sent: live SET and PUBLISH, bundles, gestures, rule actions, MQTT and OSC, other pods, LOGGED, REPLAY, QUERY, federation. They applied only to snapshots and GET.
- The snapshot after WELCOME holds only what the token may read.
- GET needs a `read` or `admin` scope; `write` no longer allows it.
- A SET with `unlock` from a session that does not hold the param's lock is refused with ERROR 401. Before, it skipped the lock check, so any client could overwrite a locked param.
- A subscription or REPLAY pattern must fall inside a read scope as a pattern (`read:/a/*` no longer covers `/a/**` or `/a/x**`). Capability token delegation follows the same rule.
- REPLAY returns only entries the pattern matches and the session may read (the SQLite and DefraDB journals over-matched).
- ANNOUNCE needs write access to the announced address; QUERY returns only readable definitions; the signal registry's size limit is enforced.
- Federation peers need a `federation:` scope (or admin) in authenticated mode.
- Relay guests: the relay chooses guest ids and returns a `guest_secret`; a client can no longer take another guest's id.
- Relay auth: `--no-guest` and `--no-register` turn off the endpoints that give anyone a token (without an app config they still grant `read:/** write:/**`, as in 4.5, now with a warning); `--trusted-proxy` for rate limits behind a proxy; Argon2 off the async runtime with fair queuing; login failures no longer lock out other users or reveal which usernames exist.
- Relay tokens: every token expires (`--token-ttl 0` is read as a year, with a warning), signed tokens without expiry invalid, `--token-audience`, entity tokens expire (30 days by default), `POST /auth/logout` and `POST /auth/revoke`.
- Admin APIs (`/auth/revoke`, entities, journal) only on `--admin-port` (loopback by default); health and metrics on loopback by default; HTTP listeners have timeouts.
- A session ends with its token: it is closed at expiry (ERROR 302), and every `--token-recheck` seconds (default 15) a revoked or unknown token closes it (300) and changed scopes close it (301). 4.5 checked a token only at HELLO.
- MQTT clients of an authenticated router are held to their token: CONNECT needs it as the password, SUBSCRIBE a read scope, PUBLISH a write scope. 4.5 served MQTT without authentication and with full access.
- App-config write rules and lenses apply to every write: SETs in a BUNDLE, MQTT PUBLISH and OSC (only a plain SET before).
- A federation peer's SET or PUBLISH inside a BUNDLE is held to its declared namespaces.
- Capability tokens: every link of a delegation chain is verified (4.5 never checked link signatures); a token with an audience is a grant only its holder delegates from; root tokens can carry a subject, and write rules refuse tokens without one; write scopes can be limited to signal types; scopes a router refuses are not signed.
- Relay usernames that differ only in ASCII case from an existing one are refused (409).
- `POST /api/entities/{id}/token` removed (it took a private key over the network).
- `--allow-anonymous-mqtt` and `--mqtt-anonymous-scopes`: an authenticated relay lets MQTT clients that give no password in, with read and write on the MQTT namespace or with the scopes listed. A password is still checked as a token. Rust: `MqttServerConfig.anonymous_scopes`, `Session::set_scopes_without_token`.
- MQTT over TLS with `--mqtt-tls` (and `--cert`/`--key`); an authenticated relay warns about plaintext MQTT and about OSC unless told `--allow-plaintext-mqtt` or `--allow-unauthenticated-osc`.
- Rendezvous is off unless `--rendezvous-port`; unregister and refresh need the registration secret; with auth, register and discover need a token.
- Write-rule refusals no longer reveal whether hidden state exists; session ids are no longer sent to other clients.
- E2E wire v2 (`clasp-crypto`, `@clasp-to/crypto`): signed and addressed key exchange, identity-key TOFU, replacements only from pinned members, envelopes bound to address and sender, HMAC password proofs with nothing derived from the password published.
- Key files and token stores are written 0600.
- HTTP bridge: loopback by default, bearer token, CORS only for listed origins.
- Bridge app: log text rendered as text, no navigation or new windows, file access limited to picked files, Electron 43 with fuses.
- CI and release: actions pinned to SHAs, `cargo audit` gate, signed checksums and images, demo deploy checks the SSH host key.
- `@clasp-to/sdk` and `@clasp-to/crypto`: `encrypted: true` and `CryptoClient` sent plaintext when no encrypted session covered the address or the group key had not arrived. They now refuse to send.

### Breaking

- Addresses and patterns are limited to 1024 bytes, 64 segments and 8 `**` (ERROR 200). An empty segment in the middle (`/a//b`) is still taken, as in 4.5, but is deprecated: a cluster keeps it on one pod.
- A trailing `**` matches one or more segments everywhere: `/lights/**` no longer matches `/lights`.
- E2E wire v2 does not interoperate with v1.
- Rust API: new enum variants (`Message::Logged`, `MessageType::Logged`, `Action::Federation`, `CapError::InvalidScope`, `ValidationResult::Unavailable`); new struct fields; `Session::send` family replaced by the router's `Deliverer`; `StateStoreConfig.max_bytes`; `TokenSigner::issue` takes a `Duration`; `health_router` replaces `start_health_server`; `GestureRegistry::process` takes the session; `Session::take_rate` replaces `check_rate_limit`; `Router::shared_state()` returns the `Arc<RouterState>` alone; `MqttServerAdapter::new` and `OscServerAdapter::new` are crate-private (serve them with `serve_all`); `RelayConfig` converts from `Cli` with `TryFrom`.
- Capability tokens delegated with 4.5 fail verification and must be delegated again; `clasp token cap delegate --key` is the delegator's own key.
- MQTT clients of an authenticated relay need a token with scopes.
- The JS, Python and Rust clients stop reconnecting when the router refuses their token (ERROR 300 or 302 before WELCOME). Python raises `TokenRefusedError`; Rust fails `connect()` with `ClientError::TokenRefused`.
- Python router errors (a refused write, a rate limit) go to `on_error` as `RouterError` instead of stdout.
- Relay flags: see the upgrade guide (`--app-config`, `--admin-port`, health and metrics hosts, MQTT and OSC on authenticated relays, rendezvous, federation token scopes). App config rule paths with `**` before the last segment are refused.
- `clasp-embedded`: subscribe encoders take an id, and `Message::Set` carries a `ValueRef`.
- `clasp http --cors` removed; `clasp bridge` binds 127.0.0.1.
- sACN channels move by one (start code handled per the standard).
- Lock refusals are ERROR 401 (was 400).
- `@clasp-to/sdk`: `RelayBuilder.journal()` takes only a path; the log level goes in `RUST_LOG`.
- Chat app: room E2E on `@clasp-to/crypto` v2 with new `chat.json` scopes; room and namespace meta carry `passwordSalt` and `passwordCheck`.
- `@clasp-to/sdk`: device calls match the relay. `Device.createChild`, `provision`, `provisionBatch`, `children` and `revoke` are gone (the relay never had them), and `RegistryClient` uses the registry's field names.
- `@clasp-to/sdk`: `RelayBuilder.tls()` also serves `wss://`, and `toKubernetes()` passes flags.

### Deprecated

- 4.5 relay command lines. A 5.0 relay given one starts and behaves as 4.5 did, logging a warning for each option it reads so: an app config picked up from `/etc/clasp` or `./config` without `--app-config`; `--auth-port` without an app config (full access for guests and logins); `--token-ttl 0` (now a year); plaintext MQTT and OSC on an authenticated relay; `--persist-interval 0` (now 30 s); `--cert`/`--key` that nothing uses; `--trust-anchor` or `--registry-db` without `--auth-port`; a 4.5 flag for a feature the binary lacks; an `--admin-token` file without a `cpsk_` token; an app config rule with `**` before its last segment; two rules in a `--rules` file with the same id (the later is used). See the upgrade guide, step 3.
- An address or pattern without its leading `/` (`room/x`, `room/**`), as 4.x apps sent. A router adds the `/` and sends that client its own spelling back, so such apps keep working, and subscriptions without the slash now work too (4.x refused them).
- An address with an empty segment in the middle (`/a//b`). It works on one relay as in 4.5; a cluster keeps it on the pod it was written to.

### Added

- `clasp-relay --max-queued-bytes`: the bytes of droppable messages queued for one WebSocket client before its drop policy applies (1 MiB as before). For clients that take bursts from many publishers. Router: `MultiProtocolConfig::websocket_config`, `Router::serve_websocket_with`, `clasp_router::WebSocketConfig`.
- `clasp-relay --max-queued-messages`: the number of droppable messages queued for one WebSocket client (256 as before). Small messages fill this before `--max-queued-bytes`, so a client that takes bursts needs both raised.
- Resumable subscriptions and LOGGED events (`@clasp-to/core` 4.4.0, Rust, Python).
- GET of a missing address fails at once against a 5.0 router (HELLO feature `notfound`).
- The router's WELCOME in the clients: Rust `Clasp::server()` (`ServerInfo`), JS `client.server`, Python `client.server` (`ServerInfo`), with its name, version and features (`resume` says it has an event log). JS: a live SET's callback gets `meta` with its revision, as snapshot values did.
- GET correlation ids (WELCOME feature `getid`): a 5.0 router returns a GET's id on its reply (SNAPSHOT, ERROR 201 or 301). `GetMessage` and `SnapshotMessage` have a `correlation_id` (Rust) or `correlationId` (JS, Python); without one the encoding is 4.5's.
- Clusters: several relay pods on a NATS bus (`--nats-url`). CLASP, MQTT, OSC and rule writes cross pods; a pod that starts to need a subject asks the others for its values over `clasp-state.>`, answered by the pod that minted each value; pods publish liveness beats; session ids carry the pod; P2P signals cross pods with NATS alone (Redis presence optional); `--welcome-snapshot full|empty` (empty by default in a cluster); `--max-bus-subjects`; REPLAY across pods from a JetStream event log.
- `--state-backend kv`: a cluster keeps its params in NATS JetStream key-value buckets (`--kv-replicas`), so values survive every pod restarting and a GET answers the newest value on any pod. A pod keeps in memory only the params its subscribers may need and those set or read in from the buckets in the last `--param-cache-keep` seconds; a SET with an expected revision on a param no subscriber on the pod watches is checked against the buckets.
- `--strict-params` (with `--state-backend kv`): writes to matching addresses are decided in the param buckets with a compare-and-set, so an expected revision or a lock holds across every pod, with a renewed lease (`--strict-lock-lease`). Rust: `Router::with_strict_params`, `Router::with_strict_lock_lease`.
- HELLO feature `noack`: a client that lists it gets no ACK for a SET or BUNDLE that succeeds (every 5.0 client lists it).
- Subscription `max_rate` and `epsilon` are honored by the router (they were ignored); Rust `Clasp::subscribe_with`.
- Metrics: histograms with buckets, handshakes, frames and bytes in and out, deliveries by path, coalescing, queue depths, bus, state sync and param bucket counters.
- `clasp bridge -b PROTOCOL` runs any of the nine bridges; every bridge takes a `namespace`; Art-Net `subnet` and `net`.
- Python `max_reconnect_attempts`.
- Rust `Value` converts from `serde_json::Value`, `Vec<T>` and `HashMap<String, T>`.
- `clasp-bench`, a load generator for routers and clusters.
- `--ws-tls`: the relay serves WebSocket over TLS (`wss://`) with `--cert` and `--key` (rustls, aws-lc-rs, session tickets), reloads a renewed certificate without a restart, and still answers a plain HTTP probe. About 9 KB per idle connection, against 110 to 230 KB through Caddy. `WebSocketServer::with_tls` and `Router::serve_websocket_tls` behind the `websocket-tls` feature of `clasp-transport` and `clasp-router`.
- `--rate-limit` and `--rate-burst` (token bucket, open mode too); `--max-params`, `--max-state-bytes`; `--journal-max-entries` with automatic compaction; `--max-sessions` on `clasp-router`.
- `--rules` reads the documented file format.
- `clasp pub` and `clasp sub`; `clasp token entity mint --audience`.
- `egress-oracle` test feature that checks every frame against scopes and policy.
- JS SDK: `discover()` against the relay's rendezvous server; `RelayBuilder` `noGuest()`, `noRegister()`, `healthHost()`, `toEnvVars()`.
- `@clasp-to/crypto`: `onGroupKey` callback.
- `clasp_embedded::pattern::matches`.
- Relay app config: write check `state_null` (passes while nothing is stored at the lookup), write check `segment_not_state_field` (a path segment must not equal a field of a stored map), and `unless_set` on a visibility rule (hidden while the named state is set).
- `@clasp-to/core`: `set()` takes `lock`, `unlock` and `revision`.
- Docs: [Limits](docs/concepts/limits.md), [Operations](docs/deployment/operations.md), [TouchOSC to lights](docs/protocols/touchosc-to-lights.md), a [security policy](SECURITY.md), and `llms.txt` on both sites.

### Fixed

- SDK rule builder: `onSessionJoin`, `onSessionLeave` and the `map`, `round` and `abs` transforms throw, since a relay given them would not start; `{ gt: 1, lt: 5 }` gives both conditions (only the first was kept).
- OSC bridge: an OSC bundle's timetag is converted from the NTP epoch, so a timed bundle runs at its time (it landed about 70 years ahead and was refused).
- Python: an event whose value is `0`, `False` or `""` reaches subscribers as that value (it was `None`).
- Relay: an `on_interval` rule with `seconds: 0` is skipped with a warning (its timer task panicked, as in 4.5).
- Demos app: when the relay refuses its token (expired, revoked, or unknown after a restart), a signed-in user is asked to sign in again and a guest gets a fresh token, instead of the client retrying the same token forever, including when the page opens with an expired saved token.
- Chat app: the room creator can promote and demote admins, rename the room, and change its visibility and password. New rooms and DMs now carry `creatorId` in their meta, which the relay's chat rules check; before, the relay refused all of these with ERROR 403. Rooms created earlier keep the old behavior. A meta write must name its writer as `creatorId` (`chat.json`), the app waits for the room meta before writing it, and turning on encryption no longer drops the room password.
- Chat app: Kick works (the relay refused it before) by writing a kick record the member's app honors; Ban is enforced by the relay, which refuses a banned member's writes under the room and stops sending them the room. No one can kick or ban the room's creator, and a banned admin moderates no one.
- Chat app: an invite link opened by a full page load while the app was not connected lost the invite on the way to the welcome screen; it is now kept, and the room is joined after connecting.
- Chat app: after someone reloaded the page, their messages showed "Signature verification failed" to members who had seen them before; the app now fetches the sender's current signing key and checks again.
- `clasp-relay --cors-origin '*'` no longer panics at startup; it allows any origin.
- MQTT server: with a `--mqtt-namespace` other than `/mqtt`, messages to MQTT subscribers carried the namespace in their topic, so no subscriber's filter matched them. A message fanned out to many MQTT subscribers is now converted to an MQTT packet once, not once per subscriber.
- Clusters: after a NATS outage a pod sends the latest value of each param set meanwhile and only recent events (`--nats-max-event-age`, default 5 s), and drops stream samples and gesture starts and moves, instead of its whole backlog in order up to a minute late; with 8 MiB waiting it kept the oldest and dropped the newest. Counted in `clasp_bus_stale_publishes_total`.
- Clusters: a param scan no longer misses a bucket when its first pull finds no responder (a race in a JetStream cluster). After a reconnect, scan failures are logged one line per 10 s instead of one per subject.
- Clusters: a pod whose NATS connection goes silent (packets dropped, not refused) notices in 10 to 15 s and reconnects; it took nearly two minutes, and until then it missed every cross-pod signal. A failed param write-back logs one warning per flush, not one per param.
- A param write is no longer refused after the router's clock steps back (an NTP correction, a VM restore). Last write wins compared the router's own clock at each write, so after a step back of N seconds every write to an existing param was refused for N seconds. A write now wins by arrival, and the stored time never goes back. In 4.5 too.
- A client's GET ends only with its own reply (Rust, JS, Python against a 5.0 router). The SNAPSHOT sent after WELCOME or after a SUBSCRIBE could answer it with a value older than one the client had just written, and two GETs of one address could end each other. A refused GET now fails at once instead of timing out, and a GET waiting when the connection drops is asked again after the reconnect.
- The Rust client connects to a URL with a query and no path (`ws://host:7330?ns=a`); the handshake was refused.
- A federation leaf applies every write the hub sends it. It checked the hub's revision against its own copy's, so only the first write to each param applied and later ones were dropped with a revision conflict.
- A param lock ends when its session does (disconnect, timeout, eviction). Before, it lasted until the param expired, and the client's next session could not unlock it.
- Journal recovery restores the newest value of each param (only the first write since the last snapshot came back).
- Large snapshots are split by size (frames past the payload limit were dropped silently).
- A subscription callback gets each value once per connection: the snapshot after WELCOME and the one each SUBSCRIBE gets no longer both call it, and after a reconnect it gets the current values once, as in 4.x. A throwing JS callback no longer stops other subscriptions.
- `*` and `**` match the same way in the router, snapshots, scopes, journals and every client (JS, Python, Rust, Arduino, embedded, Bridge app). Other glob characters (`?`, `[...]`, `{a,b}`) are literal for live delivery; use only `*` and `**` in patterns.
- `max_sessions` holds under concurrent connects and covers QUIC.
- Rust `Clasp::close()` closes the connection, after writing what was queued (up to 2 s). It dropped up to the last 100 messages sent before it.
- JS `timeline()` takes the timeline as one object as well as keyframes and options, `gesture()` takes `{ id, phase, ...payload }` as one object, and `disconnect()` is the same as `close()`.
- `tools/clasp-test` builds again, and its pub/sub and parameter checks fail when messages are missing or wrong (they passed regardless).
- Rust `CryptoClient` sends maps, so JS peers can decrypt them.
- OSC adapter strips the configured namespace (it stripped a fixed `/osc`).
- Idle sessions are pinged before being closed (ERROR 502).
- Gestures are keyed per session; a second client with the same gesture id no longer ends the first one's.
- `--rules` examples from the docs load; `clasp_rules::parse_rules_file` refuses repeated rule ids (the relay uses the later rule, with a warning).
- Bridge factory option types are checked; MQTT TLS schemes work; Art-Net and DMX round floats.
- Bridge app connection forms are used as entered; `clasp-router` flags it passed that did not exist.
- Python `__version__` matches the package.
- Rust P2P raises `P2PEvent::Connected` once per link (it came twice, once per side of the handshake).
- `clasp entity` sends an admin token (`--token`, `CLASP_ADMIN_TOKEN`) and `create` sends `entity_type` and `public_key` (`--key` or `--public-key`); every entity command was refused before.
- Timelines carry their keyframes: a Timeline PUBLISH carries them as its value, a map that subscribers read with `timelineFrom` (JS), `timeline_from` (Python) or `TimelineData::from_value` (Rust). Before, every timeline arrived empty. JS `PublishMessage`'s unsent `keyframes` and `loop` are deprecated.
- Rust `send_p2p` without a direct link now sends through the router (it returned `SendResult::Relay` and sent nothing); the peer gets `P2PEvent::Data`.
- Scheduled bundles apply at their timestamp; the router applied every bundle on arrival. Up to an hour ahead, 256 (about 1 MiB) waiting per session, dropped when the session ends.
- Gesture moves reach subscribers during a drag, at most once every coalescing interval (16 ms); coalescing only sent a move once the gesture paused, so fast input showed no movement until `end`. A 0 interval turns coalescing off (it held moves until `end`).
- Chat app: password rooms and namespaces ask for their password again on a 5.0 relay; nothing is sent in the clear in an encrypted room without a key.
- Messages from one publisher reach every subscriber in order (with more than 10 subscribers they could arrive swapped); concurrent writes to one param reach subscribers in revision order and every subscriber ends on the value the router holds.
- A new subscriber no longer ends on an older value than the router holds when a write races its snapshot.
- A full outbound queue no longer drops replies (SNAPSHOT, GET results, ERROR) or events to make room for params and streams.
- BUNDLE: a SET the store refuses gets its ERROR; rules fire for bundled SETs and PUBLISHes; a bundled PUBLISH is journaled.
- Rules fire for MQTT and OSC writes; an MQTT QoS 1 PUBLISH the store refuses is acknowledged instead of being resent forever.
- Client `get` (JS, Python, Rust) asks the router unless a subscription keeps the cached value current.
- JS client: subscriptions come back after a reconnect with their `maxRate` and `epsilon`; `ClaspBuilder.connect()` closes the client it made when the connect fails.
- Python client: after a drop it keeps trying to reconnect (it made one attempt), and subscribes again after a reconnect.
- A token that cannot be checked right now (store unreadable) gets ERROR 503 instead of 300.
- WASM P2P no longer traps when a peer disconnects during signalling.
- Relay: a database or app config it cannot open is a startup error, not a panic; NATS over TLS no longer panics at startup; a shared event log's consumer starts after what is already logged.
- Federation RequestSync answers with one snapshot holding each param once.
- Bridges: Art-Net output under a namespace of more than one segment; Socket.IO namespaces; the Bridge app's x64 macOS build bundled arm64 binaries.
- Release builds of `clasp-router`, `clasp` and the Bridge app's service unwind on panic instead of aborting.
- `@clasp-to/core` on Node stopped reconnecting after one refused attempt.
- `@clasp-to/core` from esm.sh and bundlers that use the `browser` condition was an empty module.
- A damaged `--persist` file is kept under another name. It was overwritten by the next snapshot.
- Bridge app: it only received. Values now go from the router out through a connection, signal routes and presets work, OSC bundles arrive, and a failed test signal shows the real error.
- Bridge app: a connection uses the router it was given, remote ones included, instead of the first local one. Direct links, which never worked, become signal routes. The CLI export prints commands `clasp bridge` accepts, without secrets.
- Arduino library: buffer sizes cannot disagree between files, subscriptions come back after a reconnect, an oversized frame no longer breaks the stream, and it builds for ESP8266.
- `clasp-embedded` checks every length before it reads, and decodes snapshots.
- `@clasp-to/relay`: port 0 picks a free port, and a relay with TLS reports a `wss://` URL.
- Docs site, relay configurator: presets that work as they are, admin commands on `/auth/...`, bridge commands that 5.0 accepts.

### Performance and limits

- Subscription matching is an automaton, linear in the address (nested `**` stalled the router).
- WebSocket and QUIC handshakes run in their own tasks with timeouts and a cap on pending handshakes.
- Outbound queues are bounded in bytes, with a write timeout; one WebSocket message is one CLASP frame.
- MQTT and OSC servers: connection deadlines, malformed-packet handling, session caps, OSC nesting limit.
- The param store evicts per namespace and is bounded in bytes.
- The journal appends from one ordered, bounded queue; SQLite journal and registry work run on the blocking pool.
- The NATS bus never blocks publishers; bus interest changes do not wait on NATS; the relay retries NATS at startup and accepts several servers.
- REPLAY and the admin journal API return at most 1000 entries a request.
- Outbound coalescing finds a queued param in O(1); the state store indexes addresses in order, so a snapshot of one namespace reads only that namespace (16 ms to 11 µs at 100,000 params).
- WebSocket connections read on the session task and frames are shared across subscribers without copies (tokio-tungstenite 0.30); an idle connection costs about half the memory it did. The relay uses mimalloc and a fat-LTO release build.
- A further 2 KB or so off each idle connection (about 20%: 10.7 to 8.3 KB bare, 12.3 to 10.1 KB subscribed, measured locally): a 2 KiB WebSocket read buffer instead of 4 KiB, one shared router config instead of a copy per connection, and scheduled-bundle state made only for sessions that schedule.
- MQTT connections are held to `--max-subscriptions`; state-sync answers run at most 2 at a time per pod; each NATS subscription buffers 4096 messages.
- A slow client logs one warning per notification window instead of one per dropped message.
- Connection logs (WebSocket accept, session created, disconnect, plain HTTP probes) are at `debug`, and the relay writes logs through a bounded queue on its own thread, dropping lines with a warning instead of blocking a worker when its output is slow. At `info`, 10,000 connections took a third of a 1 GB droplet's CPU in journald and rsyslog.
- The relay's HTTP connections are closed at a deadline.
- DigitalOcean marketplace image: the conntrack table is raised to 131072 entries and loaded at boot. Docker's published ports track every connection, and on a 1 GB droplet the kernel's default of 8192 entries stopped new connections at about 8000 clients, 4000 through Caddy (found by the benchmark rig, `tools/clasp-bench/rig`).
- In a cluster with `--replay-pattern`, each pod reads from the event log only the namespaces its subscriptions can match, so with namespace affinity at the load balancer (cluster guide) a pod reads its share of the logged events. `clasp-bus` adds `JetStreamLog::live_on` and `end_live`.

### Dependencies and build

- Rust 1.89 minimum (rusqlite 0.44, async-nats 0.53); CI builds on 1.89.
- RustSec fixes across both lockfiles; wasmtime 36 LTS (clasp-lens needs 36.0.25 or later, for RUSTSEC-2026-0691 and -0693); rumqttc 0.25; p256 and k256 0.14.
- Lockfiles committed, builds `--locked`; images and actions pinned; relay images run as uid 999.
- `cargo publish --workspace` publishes every crate in one step.
- tokio-tungstenite 0.30; webrtc 0.14; QUIC and MQTT over TLS on aws-lc-rs, preferring post-quantum hybrid key exchange.
- CI runs `cargo deny` (licenses, bans, sources) on both workspaces with every feature.
- Unused dependencies removed (clasp-bridge `tower`, clasp-cli `ctrlc` and `toml`, clasp-identity `serde_json` and `unsigned-varint`, clasp-rules `tokio` and `tracing`); `clasp-wasm` pulls `serde-wasm-bindgen` only with `p2p`. `clasp-service --no-default-features` now builds without the default bridges (the workspace entry ignored its `default-features = false`).
- Bridge app: vite 8 and vitest 5; its page loads from `app://bridge` and settings saved by 4.x are copied over on first start.

## [4.5.0] - 2026-03-29

- Relay: LensVM transforms (`--lenses`, `lens` feature), DefraDB journal backend (`--journal-backend defra`), journal query API under `/api/journal/*`.
- Router: `SignalTransform` trait, applied to SETs.
- CLI: `identity`, `entity`, `journal` and `crypto` subcommands.
- `@clasp-to/sdk`: `RegistryClient`, `JournalClient`, `toEntityId` and `toDid`.
- DigitalOcean Marketplace image, with the interactive `clasp-setup`.

## [4.4.0] - 2026-03-28

- New `clasp-lens` crate: WASM signal transforms on wasmtime, and `clasp lens validate`, `info` and `test`.
- DefraDB access control (ACP) for configuration documents; `DefraConfigStore::new_with_acp()`.
- `clasp-identity` `secp256k1` feature: a DefraDB identity derived from the Ed25519 identity (`clasp identity derive-defra`).

## [4.3.1] - 2026-03-27

- Bridge app: fixes for lost edits, broken transforms and IPC races.
- Docs site: mobile navigation and tables; DefraDB section.

## [4.3.0] - 2026-03-26

- New `@clasp-to/sdk` and `@clasp-to/relay` packages.
- Arduino library; TCP transport; a CDN browser bundle of `@clasp-to/core`.

## [4.2.0] - 2026-03-08

- Per-message TTL on SET.

## [4.1.0] - 2026-03-05

- End-to-end encryption: new `clasp-crypto` crate and `@clasp-to/crypto` package (AES-256-GCM, ECDH P-256, HKDF-SHA256, trust on first use, key rotation, replay protection), with a `CryptoClient` wrapper. The router never holds keys.

## [4.0.3] - 2026-02-22

- Relay: WebSocket upgrades through a proxy are accepted.

## [4.0.2] - 2026-02-22

- Relay: plain HTTP requests on the WebSocket port (health probes) are answered instead of refused.

## [4.0.1] - 2026-02-22

- 4.0.0 (published without a tag) and 4.0.1: distributed infrastructure, with journal, capability tokens, entity registry, rules engine and federation, as crates and relay features.
- `clasp-relay` is a library as well as a binary, and takes auth scopes and write validators as arguments.

## [3.5.0] - 2026-02-19

- Chat app security: granular read scopes, a write validator for DMs and friend requests, and a snapshot filter that strips other users' private data.
- `Session::has_strict_read_scope()` in `clasp-router`.

## [3.4.0] - 2026-02-18

- CLASP Chat reference app.

## [3.3.0] - 2026-01-26

- P2P: `send_p2p`, routing modes (`PreferP2P`, `P2POnly`, `ServerOnly`), data and connection failure events. 3.3.1 fixed video streaming and guarded payload sizes; 3.3.2 fixed the site.

## [3.2.0] - 2026-01-26

- Param and signal TTLs (`--param-ttl`, `--signal-ttl`, `--no-ttl`); ERROR 503 to a client whose buffer overflows; WAN discovery through a rendezvous server.

## [3.1.0] - 2026-01-25

- MQTT and OSC server adapters on the router, `serve_all()` and `MultiProtocolConfig`; per-client rate limits; relay `--mqtt-port`, `--osc-port`, `--quic-port`.

## [3.0.1] - 2026-01-23

- Documentation rewrite; test fixes.

## [0.1.0] - 2026-01-15

- First development releases (0.1.0 to 0.1.9): the binary protocol and its five signal types, router, WebSocket, QUIC, UDP and WebRTC transports, protocol bridges, Rust, JavaScript and Python clients, the `no_std` embedded client, the CLI and the desktop Bridge app.
