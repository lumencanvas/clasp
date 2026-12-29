---
title: Reference
description: Complete reference documentation for CLASP
order: 1
---

# Reference

Complete reference documentation for CLASP CLIs, protocol specification, configuration schemas, and SDK APIs.

## Upgrading

- [Upgrading to 5.0](upgrading-to-5.0.md): what changes for apps, devices and deployments on 4.x, and what to do

## For coding assistants

- [LLM Reference](llm-reference.md): the whole API on one page, with the common mistakes listed first

## CLIs

- [Relay CLI Reference](relay-cli.md): complete `clasp-relay` command-line reference
- [CLASP CLI Reference](clasp-cli.md): complete `clasp` command-line reference

## Operations

- [Metrics](metrics.md): the Prometheus metrics of the relay and router

## Protocol

- [Wire Protocol Specification](protocol-spec.md): binary frame format, message types, value encoding

## Configuration Schemas

- [App Config Schema](app-config-schema.md): JSON schema for scopes, write rules, snapshot transforms, and rate limits
- [Rules Schema](rules-schema.md): complete JSON schema for the rules engine
- [Router Config](router-config.md): `RouterConfig` reference for embedding routers in Rust

## Transforms

- [WASM Transforms](../transforms/wasm-transforms.md): custom signal transforms via LensVM WebAssembly modules
- [Authoring Lenses](../transforms/authoring-lenses.md): writing custom WASM lens modules in Rust

## Transports

- [Transport Guide](../core/transports.md): WebSocket, QUIC, TCP, UDP, Serial, BLE configuration and usage

## SDK APIs

### Rust

- [Rust Crates Overview](rust-crates.md): all CLASP Rust crates, dependencies, and feature flags

### JavaScript

- [JavaScript API](js-api.md): complete `@clasp-to/core` API reference

### Python

- [Python API](python-api.md): complete `clasp-to` API reference

## Bridges

- [OSC Bridge](../protocols/osc.md): OSC to CLASP mapping
- [MIDI Bridge](../protocols/midi.md): MIDI to CLASP mapping
- [Art-Net Bridge](../protocols/artnet.md): Art-Net to CLASP mapping
- [DMX Bridge](../protocols/dmx.md): DMX to CLASP mapping
- [MQTT Bridge](../protocols/mqtt.md): MQTT to CLASP mapping
- [sACN Bridge](../protocols/sacn.md): sACN to CLASP mapping
- [HTTP Bridge](../protocols/http.md): HTTP to CLASP mapping
- [Industrial Gateways](../protocols/industrial.md): PLC points as params, polling, status and safe writes
- [Modbus Gateway](../protocols/modbus.md): Modbus TCP and RTU sources and options
- [OPC UA Gateway](../protocols/opcua.md): OPC UA node ids, subscriptions, security and options
- [Siemens S7 Gateway](../protocols/s7.md): S7 addresses and types, PLC setup, TIA Portal tag tables and options
- [Mitsubishi MELSEC Gateway](../protocols/melsec.md): devices and types, opening a port for MC protocol in GX Works, and options
- [Omron FINS Gateway](../protocols/fins.md): addresses and types, node numbers, FINS/TCP, and options
- [MTConnect Gateway](../protocols/mtconnect.md): machine tools through their agent, data items as params, conditions, and options
- [OPC UA PubSub Gateway](../protocols/opcua-pubsub.md): data sets on UDP multicast or an MQTT broker, metadata, quality, and options
- [KNX Gateway](../protocols/knx.md): group addresses and datapoint types, ETS imports, tunnelling and routing, and options
- [CAN Gateway](../protocols/can.md): DBC signals, slcan adapters, serial servers and SocketCAN, writes, and options
- [J1939 Gateway](../protocols/j1939.md): parameter groups from any node, trouble codes, VIN, nodes, requests, writes, and options
- [CANopen Gateway](../protocols/canopen.md): nodes and objects by index or EDS name, SDO and PDOs, node states, emergencies, NMT and SYNC, and options
- [M-Bus Gateway](../protocols/mbus.md): meters by primary or secondary address, records by name, units, quality, the bus search, and options
- [IEC 104 Gateway](../protocols/iec104.md): information objects and their quality, commands with select before operate, interrogations, and options
- [IEC 61850 Gateway](../protocols/iec61850.md): object references and their quality, reports (buffered ones resumed), settings, controls by their ctlModel, and options
- [IEC 61850 GOOSE Gateway](../protocols/iec61850-goose.md): data set members by place, streams from the SCD file, time allowed to live, simulation, the privilege raw Ethernet needs, and capture files
- [Allen-Bradley Logix Gateway](../protocols/logix.md): tag names, slots and routes, browsing, Studio 5000 tag exports and options
- [BACnet/IP Gateway](../protocols/bacnet.md): objects and properties, priorities, status flags, changes of value, browsing and options
- [Beckhoff TwinCAT (ADS) Gateway](../protocols/ads.md): symbol names, AMS routes and NetIds, browsing and options
- [Sparkplug B Gateway](../protocols/sparkplug.md): Sparkplug addresses, births and deaths, quality, writes and options, and the edge node that publishes params
- [Zigbee2MQTT Gateway](../protocols/zigbee2mqtt.md): Zigbee devices and groups from the device list, actions as events, availability, writes and options
- [Z-Wave JS UI Gateway](../protocols/zwave-js-ui.md): nodes and values through its MQTT API, dead nodes, writes the node confirms, and options
- [LoRaWAN Gateways](../protocols/lorawan.md): ChirpStack and The Things Stack uplinks as params, the radio's view, stale devices, downlinks and options

## Next Steps

Start with whichever reference you need. For a guided introduction, see the [Getting Started](../getting-started/README.md) guide. For architecture context, see the [Architecture](../concepts/architecture.md) explanation.
