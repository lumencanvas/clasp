---
title: KNX Gateway
description: Read and write a KNX building automation bus as CLASP params through a KNXnet/IP interface or router, by group address and datapoint type
order: 16
---

# KNX Gateway

Read and write the lights, blinds, heating, sensors and switches on a KNX bus as CLASP params. KNX is the building automation standard of most European homes and commercial buildings, and the gateway reaches the bus the way ETS does: through a KNX IP interface (tunnelling, over UDP or TCP) or a KNX IP router (routing). Each point is a group address with its datapoint type; the gateway hears every telegram to those addresses, so a change on the bus is a change in CLASP at once. How points, status, quality and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to KNX.

The protocol itself comes from the [`knust`](https://crates.io/crates/knust) crate.

## Quick Start

Give the gateway the IP interface's address and the group addresses to bring in:

```bash
clasp bridge -b knx -a 10.0.0.40 -o namespace=/home -o writes=true \
  -o 'points=[{"name":"kitchen","source":"1/1/1 1.001","access":"readwrite"},{"name":"temp","source":"3/0/1 9.001"}]'
```

`/home/kitchen` is the kitchen light (true or false) and setting it switches the light; `/home/temp` is the room temperature in degrees. `/home/_status` says whether the interface answers. Once connected the gateway asks for each readable group address's value, a few each second, so values are there without waiting for the bus.

A project's group addresses are easier to paste than to type: in ETS, right click **Group Addresses**, **Export Group Addresses**, CSV in either layout, and paste the file into the points table (the console and the Bridge app take it as it is), or give it as `points_csv`:

```bash
clasp bridge -b knx -a 10.0.0.40 -o points_csv=@group-addresses.csv
```

Each group address becomes a point named after it, with its datapoint type. In the three level layout, its main and middle groups' names are the folders it sits in: `/knx/lighting/ground_floor/kitchen`. Every point starts read only; make the ones to write `readwrite`.

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **KNX**), or in the Bridge app under **PLC or industrial gear**, **KNX bus**.

## Sources

A point's `source` is a group address and its datapoint type, as ETS shows them:

| Source | Meaning |
|---|---|
| `1/2/3 9.001` | Group address 1/2/3, a temperature in degrees C |
| `1/2/3 DPST-9-1` | The same, as ETS exports it |
| `1/2/3 DPT-5` | The main type alone: its first sub type, 5.001 |
| `1/234 1.001` | A two level group address |
| `4660 1.001` | A free (one number) group address |
| `1/1/1` | No type: allowed only with `"type": "bool"`, as a switch (1.001) |

The datapoint type decides the value and its unit:

| Datapoint types | Value |
|---|---|
| 1.x (switch, up/down, open/close, alarm) | A bool |
| 5.001 (dimming, blind position) | A number in percent, 0 to 100 |
| 5.003 (angle) | A number in degrees, 0 to 360 |
| 5.x, 7.x, 12.x (counts, durations), 6.x, 8.x, 13.x, 29.x | A whole number |
| 9.x (temperature, lux, humidity, wind speed), 14.x | A number |
| 16.x | Text, up to 14 characters |
| 10.x, 11.x, 19.x (time, date) and other composite types | Their text as ETS shows it, such as `2026-06-11` |

A point with no `unit` takes its datapoint type's: `C` for 9.001, `%` for 5.001, `lx` for 9.004. Ranges, scales and deadbands work as for any point.

## Writes

With `writes` on, a SET of a `readwrite` point sends a group write in its datapoint type, and the gateway publishes the value at once, for every point on that group address, since the bus does not send a client its own telegrams back. A value the type cannot hold (300 for a 5.010 count, a fraction for a whole number type) is refused before anything is sent. A KNX actuator usually reports its state on a separate status group address: give that one as its own read only point to see what the actuator did.

## Options

| Option | Default | Meaning |
|---|---|---|
| `connection` | `tunnel` | `tunnel` (KNXnet/IP tunnelling over UDP), `tcp` (tunnelling over TCP) or `routing` (the multicast group of KNX IP routers) |
| `read_on_start` | true | Ask for every readable group address's value once connected |
| `read_gap_ms` | 50 | The wait between those reads, so the bus is not flooded |
| `individual_address` | `15.15.250` | The address routing sends as; a tunnel is given one by its interface |
| `local_ip` | | This computer's address to use, when it has more than one |
| `timeout_ms` | 5000 | How long to wait for the interface |

The address is the interface's host or IP, port 3671 unless given. For routing, it is this computer's IPv4 address on the routers' network, or empty for the default.

## When Something Is Wrong

- **`_status` says `down`: the KNX IP interface did not answer**: check the address, and that the interface is on the same network (tunnelling crosses routers only if they pass UDP 3671).
- **`down`, no free tunnel**: an interface takes only a few tunnels at once (often 4 or 8), and ETS, visualisation software and other gateways each take one. Close one, or use routing if there is a KNX IP router.
- **A value never arrives**: the device on that group address does not answer reads (its R flag is off in ETS). The value comes when the device next sends it; or set the flag in ETS.
- **The link drops and comes back slowly over UDP**: a tunnel over UDP notices a lost interface only by its heartbeat, within about two minutes; a write notices sooner. Over TCP (`connection: tcp`, on interfaces that offer it) a lost link is noticed at once.
- **Numbers look wrong**: the datapoint type is not the one the devices use. ETS shows it on the group address (DPST-9-1 is a temperature, DPST-5-1 a percentage).
- **KNX Secure**: secure tunnels and secure group addresses are not taken yet.
