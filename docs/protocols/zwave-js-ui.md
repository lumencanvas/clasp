---
title: Z-Wave JS UI Gateway
description: Every Z-Wave node and value that Z-Wave JS UI puts on a broker, as CLASP params, with writes the node confirms
order: 19
---

# Z-Wave JS UI Gateway

[Z-Wave JS UI](https://zwave-js.github.io/zwave-js-ui/) (formerly zwavejs2mqtt) runs a Z-Wave network and has an MQTT gateway that publishes every value of every node. The gateway asks it for its nodes through that MQTT API, so each value arrives as a param with its type, unit, range and choices, and a write goes through the same API, whose answer says whether the node took it. No point list: the nodes are learned.

It is one of the MQTT profiles in `clasp-industrial`, beside [Zigbee2MQTT](zigbee2mqtt.md) and [LoRaWAN](lorawan.md).

## Quick Start

In Z-Wave JS UI's settings, under **MQTT**, give the broker, and leave **Disable MQTT Gateway** off. Then:

```bash
clasp bridge -b zwave-js-ui -a 10.0.0.9:1883
```

A dimmer named `dimmer` in the location `kitchen` then has `/zwave/kitchen/dimmer/Multilevel_Switch/currentValue` and `/zwave/kitchen/dimmer/Multilevel_Switch/targetValue`, and `/zwave/_status` says whether the broker answers and how many nodes are known and offline. The gateway only reads until it is given `-o writes=true`.

On a relay with the `bridges` feature, add it on the console's **Bridges** page (pick **Z-Wave JS UI**), or in its bridges file:

```json
{ "id": "zwave", "protocol": "zwave-js-ui", "addr": "10.0.0.9:1883", "options": { "writes": true } }
```

In the Bridge app: **Add input** or **Add output**, **Zigbee, Z-Wave or LoRaWAN**, then **Z-Wave devices**.

## Addresses

`<namespace>/[<location>/]<node>/<command class>/[endpoint_<n>/]<property>[/<key>]`

| Z-Wave | Address |
|---|---|
| Node 5, `dimmer` in `kitchen`: Multilevel Switch, `targetValue` | `/zwave/kitchen/dimmer/Multilevel_Switch/targetValue` |
| Node 7 with no name: Binary Switch on endpoint 2, `currentValue` | `/zwave/nodeID_7/Binary_Switch/endpoint_2/currentValue` |
| Node 9, `meter`: Meter, `value`, key `Electric_kWh_Consumed` | `/zwave/meter/Meter/value/Electric_kWh_Consumed` |

The node's name and location are the ones set in Z-Wave JS UI, so renaming a node moves its params. Endpoint 0 is left out. Spaces and other characters a segment does not take become `_`.

## What Comes In

- **The nodes** come from the API's `getNodes`, asked each time the gateway connects, when Z-Wave JS UI's gateway comes back online, and when a value arrives that no node listed (at most every 30 seconds). Each value of each node becomes a point: a number is a float, or an integer when Z-Wave JS lists states for it (with the states in its description), a boolean is true or false, and text is text. Its unit, min and max, label and description are announced with it, and whether it is readable and writeable.
- **Values** come on the gateway's topics, whichever **Topic type** (value ID or named) and **Payload type** (time-value JSON, the whole value ID, or the bare value) it is set to, with or without **Use nodes location**.
- **A stateless value**, such as a scene button's press or a notification event, is an event, not a param.
- **A dead node** (Z-Wave JS's status `Dead`) has its points marked `offline` in `_quality`. A node asleep is not marked: battery devices sleep most of the time.
- **The gateway offline** (its status topic, `<prefix>/_CLIENTS/ZWAVE_GATEWAY-<name>/status`, which is also its last will) marks every node offline, and `_status` says `down` with `Z-Wave JS UI says it is offline`.

The API is reached under the gateway's **Name** in its MQTT settings. The gateway learns it from the first of its topics it sees; with none yet after 3 seconds, it tries `zwave-js-ui` and `zwavejs2mqtt`. Give `gateway_name` when the name is something else and the gateway's topics are not retained.

## Writes

Writes are off until `writes` is true. Then a SET of a writeable value calls the API's `writeValue` with the value's ID:

- **A number**: within its min and max, sent as a whole number when it is one. When Z-Wave JS lists states for it, a state's name (such as `Off`) is taken too. true and false are 1 and 0.
- **A boolean**: true or false.
- **Text**: text.

The API's answer says what the node did. A write it says went through, is being worked on, or was done unsupervised stays; one the node refused, does not support, or has no endpoint for is refused with that reason, and the param is put back to its last value. A write with no answer within 10 seconds is put back too. A write is also refused when writes are off, the value is not writeable or does not fit, the broker is not connected, Z-Wave JS UI is offline, or the node is dead. `_status` counts writes and refusals and shows the last write and why.

## Status

`<namespace>/_status` holds what every gateway's does (see [What Else It Publishes](industrial.md#what-else-it-publishes)), with `devices` (nodes known) and `offline` (those dead). `_quality/<node>/<value>` says why a point is not good.

## Options

The address is the broker, as for the [MQTT bridge](mqtt.md): `host`, `host:port` (port 1883), or `mqtts://host` (port 8883) for TLS.

| Option | Default | What it does |
|---|---|---|
| `namespace` | `/zwave` | Where the nodes go |
| `prefix` | `zwave` | The **Prefix** in Z-Wave JS UI's MQTT settings |
| `gateway_name` | learned | The **Name** in its MQTT settings |
| `writes` | false | Write values through the API |
| `username`, `password` | none | Sign in to the broker |
| `client_id` | `clasp-<bridge id>` | The client id at the broker |
| `keep_alive` | 30 | Seconds between keep-alives, 5 to 3600 |
| `tls_ca` | the system's roots | A PEM file of the CAs to trust, for an `mqtts://` broker |

## When Something Is Wrong

- **`up`, no nodes, and an error saying there is no word from Z-Wave JS UI**: nothing came under `prefix`, and the default names did not answer. Check that Z-Wave JS UI runs with its MQTT gateway on, that `prefix` is its Prefix, and give `gateway_name` if its Name is not `zwave-js-ui`.
- **An error saying there is no answer from its gateway**: the gateway's name is known but its API does not answer. Z-Wave JS UI may have stopped, or its MQTT gateway may be disabled.
- **An error saying Z-Wave JS UI did not list its nodes**: its driver is not ready yet, usually while the Z-Wave stick starts. The gateway asks again every 15 seconds.
- **A write refused with `the node did not take it`**: a battery node may take writes only when it wakes. Check the node in Z-Wave JS UI's control panel.
