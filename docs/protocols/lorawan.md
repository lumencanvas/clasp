---
title: LoRaWAN Gateways
description: The LoRaWAN devices of ChirpStack and The Things Stack, as CLASP params from their decoded uplinks, with downlinks
order: 20
---

# LoRaWAN Gateways

A LoRaWAN sensor sends a few bytes every few minutes to a network server, which decodes them with the device's codec and passes them on over MQTT. Two gateways read that: `chirpstack` for a [ChirpStack](https://www.chirpstack.io) v4 network server, and `ttn` for [The Things Stack](https://www.thethingsindustries.com/docs/), The Things Network's included. Each uplink's decoded fields become params, beside what the radio says of it, and a write queues a downlink. No point list: a device appears with its first uplink.

They are MQTT profiles in `clasp-industrial`, beside [Zigbee2MQTT](zigbee2mqtt.md) and [Z-Wave JS UI](zwave-js-ui.md).

## Quick Start

ChirpStack, on the broker its MQTT integration publishes to:

```bash
clasp bridge -b chirpstack -a 10.0.0.9:1883
```

The Things Network, with the username and an API key from the application's **Integrations**, **MQTT** page in its console:

```bash
clasp bridge -b ttn -a mqtts://eu1.cloud.thethings.network -o username=farm-sensors@ttn -o password=@ttn-key.txt
```

Use `nam1` or `au1` in place of `eu1` for an application on those clusters. `@file` reads the key from a file, so it stays out of the shell's history.

On a relay with the `bridges` feature, add either on the console's **Bridges** page (pick **ChirpStack** or **The Things Stack**). In the Bridge app: **Add input** or **Add output**, **Zigbee, Z-Wave or LoRaWAN**, then **LoRaWAN on ChirpStack** or **LoRaWAN on The Things Stack**.

## Addresses

| | ChirpStack | The Things Stack |
|---|---|---|
| A device | `<namespace>/<application>/<device>`, by the names ChirpStack shows | `<namespace>/<device id>` |
| The decoded field `temperature` | `/lorawan/sensors/basement/temperature` | `/ttn/basement/temperature` |
| The radio's view | `/lorawan/sensors/basement/lorawan/rssi` | `/ttn/basement/lorawan/rssi` |
| Downlinks | `/lorawan/sensors/basement/lorawan/downlink` | `/ttn/basement/lorawan/downlink` |

A nested field is a folder: `{"water": {"level": 3}}` is `water/level`, up to four folders deep, below which the rest is one map. A `/` in a field's name becomes `_`. A decoded payload that is not a map is `value`. Fields keep their JSON types: a whole number is an integer, any other number a float.

Renaming a device or an application in the network server moves its params.

## What Comes In

Each uplink sets its decoded fields, when the device has a codec (ChirpStack's device profile) or a payload formatter (The Things Stack), and under `lorawan/`:

| Point | What it is |
|---|---|
| `lorawan/rssi` | Signal strength at the gateway that heard it best, dBm |
| `lorawan/snr` | Signal to noise ratio there, dB |
| `lorawan/gateways` | How many gateways heard it |
| `lorawan/frame` | The frame counter |
| `lorawan/port` | The port it came on |
| `lorawan/payload` | Its bytes, as the device sent them |
| `lorawan/seen` | When the network server received it |
| `lorawan/battery`, `lorawan/margin` | ChirpStack only, from a device status answer: the battery percent (left out on external power) and the link margin |

A field a codec stops sending keeps its last value. A device that sends nothing for a while is the usual case for LoRaWAN, so nothing is marked offline on its own; `stale_minutes` marks a device's points `uncertain: nothing heard for <n> minutes` in `_quality`, and counts it in `_status`'s `offline`, once it has been silent that long. Give it a little over twice the device's uplink interval. Losing the broker marks every point `offline`.

ChirpStack's MQTT integration must send JSON, its default (`json = true` under `[integration.mqtt]` in `chirpstack.toml`); the gateway says so in `_status` when Protobuf arrives.

## Downlinks

Writes are off until `writes` is true. Then a write of a device's `lorawan/downlink` queues a downlink for it, sent at the device's next receive window (for a class A device, after its next uplink):

| Value | Downlink |
|---|---|
| bytes, or hex text such as `"01ff"` | those bytes on port 1, unconfirmed |
| `{"port": 10, "data": "01ff"}` | on port 10; `data` may be bytes, hex text or a list of numbers 0 to 255 |
| `{"port": 10, "object": {"interval": 600}, "confirmed": true}` | the object, for the device's codec or formatter to encode, as a confirmed downlink |

The port is 1 to 223. A downlink is queued, not confirmed: the param keeps what was written, and the device's next uplinks say whether it acted on it. A write that does not fit is refused, logged and counted in `_status` with the reason. On The Things Stack the API key needs the right to write downlinks.

ChirpStack's goes to `application/<id>/device/<dev eui>/command/down`, The Things Stack's to `v3/<application>/devices/<id>/down/push` at normal priority.

## Status

`<namespace>/_status` holds what every gateway's does (see [What Else It Publishes](industrial.md#what-else-it-publishes)), with `devices` (devices heard from since the gateway started) and `offline` (those silent past `stale_minutes`).

## Options

The address is the broker, as for the [MQTT bridge](mqtt.md): `host`, `host:port` (port 1883), or `mqtts://host` (port 8883) for TLS.

| Option | Default | What it does |
|---|---|---|
| `namespace` | `/lorawan` for ChirpStack, `/ttn` for The Things Stack | Where the devices go |
| `application` | ChirpStack: every application. The Things Stack: the username | ChirpStack: one application's id to listen to. The Things Stack: the application as its topics name it, `<app id>@<tenant>` (`@ttn` on The Things Network) |
| `stale_minutes` | none | Minutes with no uplink before a device's points are uncertain, 1 to 43200 |
| `writes` | false | Queue downlinks |
| `username`, `password` | none | ChirpStack: the broker's. The Things Stack: the application's username and an API key |
| `client_id` | `clasp-<bridge id>` | The client id at the broker |
| `keep_alive` | 30 | Seconds between keep-alives, 5 to 3600 |
| `tls_ca` | the system's roots | A PEM file of the CAs to trust, for an `mqtts://` broker |

## When Something Is Wrong

- **`_status` says `down` and the broker refused the user name or password**: on The Things Stack, the username is `<app id>@ttn` (or `@<tenant>`), and the password an API key of that application, not your account's password.
- **`up` but no devices**: none has sent an uplink since the gateway started. LoRaWAN devices send when they send; check the network server's live data. On ChirpStack, check `application` is the application's id (a UUID), not its name.
- **Only `lorawan/` points**: the device has no codec or payload formatter, so only its bytes come through as `lorawan/payload`. Add one in the network server, or decode the bytes in a rule.
- **A downlink that never reaches the device**: a class A device listens only just after it sends. Check the device's downlink queue in the network server.
