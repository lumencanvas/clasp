---
title: Zigbee2MQTT Gateway
description: Every Zigbee device and group that Zigbee2MQTT puts on a broker, as CLASP params with their types and ranges
order: 18
---

# Zigbee2MQTT Gateway

[Zigbee2MQTT](https://www.zigbee2mqtt.io) runs a Zigbee network from a USB coordinator and puts each device on an MQTT broker as JSON. The gateway reads its device list, so every sensor, bulb, plug and button arrives as params with its type, unit and range before a value comes in, and sends writes back as Zigbee2MQTT expects them. No point list: the devices are learned.

It is one of the MQTT profiles in `clasp-industrial`, beside [Z-Wave JS UI](zwave-js-ui.md) and [LoRaWAN](lorawan.md). They share how they mark offline devices, publish their status and take writes, as the [industrial gateways](industrial.md) do.

## Quick Start

```bash
clasp bridge -b zigbee2mqtt -a 10.0.0.9:1883
```

The address is the broker Zigbee2MQTT publishes to, as its `configuration.yaml` says under `mqtt`. The bulb Zigbee2MQTT calls `kitchen/bulb` then has `/zigbee/kitchen/bulb/state`, `/zigbee/kitchen/bulb/brightness` and so on, and `/zigbee/_status` says whether the broker answers and how many devices are known and offline. The gateway only reads until it is given `-o writes=true`.

To try it without a coordinator, run the simulator from the repository. It brings a small MQTT broker of its own, a dimmable bulb, a sensor on a battery and a button:

```bash
cargo run -p clasp-industrial --features mqtt-profiles --example zigbee2mqtt_sim -- 127.0.0.1:1885 --broker
clasp bridge -b zigbee2mqtt -a 127.0.0.1:1885 -o writes=true
clasp pub /zigbee/kitchen/bulb/brightness 60
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **Zigbee2MQTT**), or in its bridges file:

```json
{ "id": "house", "protocol": "zigbee2mqtt", "addr": "10.0.0.9:1883", "options": { "writes": true } }
```

In the Bridge app: **Add input** or **Add output**, **Zigbee, Z-Wave or LoRaWAN**, then **Zigbee devices**.

## Addresses

| Zigbee2MQTT | Address |
|---|---|
| The property `temperature` of the device `hall/sensor` | `/zigbee/hall/sensor/temperature` |
| The property `state` of the group `downstairs` | `/zigbee/downstairs/state` |
| A press of the button `desk/button` | `/zigbee/desk/button/action`, an event |

A device's address is its friendly name, so renaming a device in Zigbee2MQTT moves its params. A name's `/` folders become address segments, and characters a segment does not take become `_`. The coordinator and disabled devices are left out.

## What Comes In

- **The device list** (`bridge/devices`, kept on the broker by Zigbee2MQTT) gives each device's exposes. Each property becomes a point: a binary one (a light's `state`) is true or false, a numeric one is a float with its unit and range, an enum is text with its choices in the description, and a composite (a bulb's `color`) is one map. The gateway announces them all, and again whenever the list changes.
- **States** (`<base>/<device>`) set the properties that came in the message. A property not in the device list is set too, read only, with the type of its first value.
- **`action`** is an event, not a param: each press arrives once, and an empty action (some devices clear it) is ignored.
- **Groups** (`bridge/groups`) become devices of their own, with the settable properties their members share, such as `state` and `brightness` for a group of bulbs.
- **Availability** (`<base>/<device>/availability`, when Zigbee2MQTT's availability feature is on) marks a device's points `offline` in `_quality` until it is back. Without that feature, devices are never marked offline.
- **`bridge/state`** saying `offline` (Zigbee2MQTT's last will) marks everything offline, and `_status` says `down` with `Zigbee2MQTT says it is offline`.
- **A device removed** from the list has its points marked `removed`.

Zigbee2MQTT keeps device states on the broker only when told to (`retain: true` per device), so after the device list arrives the gateway asks each mains powered device it has not heard from for its gettable properties (`<base>/<device>/get`), four a second. Battery devices sleep and are not asked; their values come with their next report. `read_on_start: false` turns the asking off.

## Writes

Writes are off until `writes` is true. Then a SET of a settable property goes to `<base>/<device>/set` as `{"<property>": value}`:

- **Binary**: true or false (or 1 and 0) become the device's own values, `ON` and `OFF` for most; the text `ON`, `OFF` or `TOGGLE` is taken too.
- **Numeric**: a number within the property's range, sent as a whole number when it is one. A preset the device lists (such as `coolest` for `color_temp`) is taken as text.
- **Enum**: one of its values.
- **Composite**: a map of its parts, such as `{"x": 0.3, "y": 0.3}` for `color`.

A write is refused, and the param put back to its last value, when writes are off, the property is not settable, the value does not fit, the broker is not connected, Zigbee2MQTT is offline, or the device is. A property Zigbee2MQTT publishes back is put back too if no new state comes within 10 seconds; one it does not publish (set only) is taken as queued. `_status` counts writes and refusals and shows the last write and why it failed.

## Status

`<namespace>/_status` holds what every gateway's does (see [What Else It Publishes](industrial.md#what-else-it-publishes)), with `devices` (devices and groups known) and `offline` (those offline). Values in doubt and points not read are counted in `uncertain` and `bad`, and `_quality/<device>/<property>` says why.

## Options

The address is the broker, as for the [MQTT bridge](mqtt.md): `host`, `host:port` (port 1883), or `mqtts://host` (port 8883) for TLS.

| Option | Default | What it does |
|---|---|---|
| `namespace` | `/zigbee` | Where the devices go |
| `base_topic` | `zigbee2mqtt` | Zigbee2MQTT's `base_topic` |
| `writes` | false | Send writes to the devices |
| `read_on_start` | true | Ask mains powered devices not heard from for their state |
| `username`, `password` | none | Sign in to the broker |
| `client_id` | `clasp-<bridge id>` | The client id at the broker; two gateways on one broker need different ones |
| `keep_alive` | 30 | Seconds between keep-alives, 5 to 3600 |
| `tls_ca` | the system's roots | A PEM file of the CAs to trust, for an `mqtts://` broker |

## When Something Is Wrong

- **`_status` says `down` with `Cannot reach the MQTT broker`**: check the address, and `username` and `password` if the broker wants them.
- **`up`, no devices, and an error saying there is no device list**: Zigbee2MQTT is not running, or `base_topic` is not the one in its configuration.
- **Devices listed, but no values**: battery devices report only when something changes or they wake. Mains devices are asked once at the start, unless `read_on_start` is false.
- **A write put back after 10 seconds**: the device did not report its new state. Check it in Zigbee2MQTT's front end; a device out of range still shows as online when availability is off.
