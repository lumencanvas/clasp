---
title: BACnet/IP Gateway
description: Read and command building controllers, air handlers, VAV boxes and meters over BACnet/IP as CLASP params
order: 18
---

# BACnet/IP Gateway

Read a BACnet/IP device's objects as CLASP params, and command the ones you allow. The gateway speaks BACnet/IP on UDP port 47808, as building controllers, air handlers, VAV boxes, chillers, meters and lighting panels answer it. Points are objects by type and instance (`AV3`, `BO1`), and the device says each one's type. How points, polling, status and writes work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md); this page covers what is particular to BACnet.

The protocol itself comes from [`bacnet-client`](https://crates.io/crates/bacnet-client), a pure Rust BACnet stack (MIT). It needs Rust 1.95, so building the CLI, the bridge service or the relay's bridges from source does too.

**Tested so far against a simulated device only.** The gateway is tested against a device run in memory by the same BACnet stack, and against the simulator below. It has not yet been run against a physical controller. Try it on a device that is not running a building first, with `writes` off, and report what you find.

## Quick Start

Put the points in a file:

```json
[
  { "name": "supply-temp", "source": "AI1", "unit": "C" },
  { "name": "zone-setpoint", "source": "AV1", "access": "readwrite", "range": [10, 30] },
  { "name": "fan-run", "source": "BO1", "access": "readwrite" },
  { "name": "mode", "source": "MV1", "access": "readwrite" }
]
```

Then start the gateway, with the device's address and the file:

```bash
clasp bridge -b bacnet -a 10.0.0.40 -o namespace=/building/ahu1 -o points=@points.json
```

`/building/ahu1/supply-temp` and the rest appear on the router, and `/building/ahu1/_status` says whether the device answers. The gateway only reads until it is given `-o writes=true`.

To see what a device holds before writing points, look through it:

```bash
clasp bridge -b bacnet -a 10.0.0.40 --browse                 # its objects, with names, values and units
clasp bridge -b bacnet -a 10.0.0.40 --browse AV1             # one object's properties
clasp bridge -b bacnet -a 10.0.0.40 --browse --as-csv > points.csv
```

To try it without a device, run the simulator from the repository. It is an air handler, device 1001, on port 47809 of this computer, with the objects above and more (its source lists them):

```bash
cargo run -p clasp-industrial --features bacnet --example bacnet_sim
clasp bridge -b bacnet -a 127.0.0.1:47809 -o points=@points.json
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **BACnet/IP**, then **Browse the device** to pick objects), or in its bridges file:

```json
{ "id": "ahu1", "protocol": "bacnet", "addr": "10.0.0.40", "options": { "namespace": "/building/ahu1", "points": [ { "name": "supply-temp", "source": "AI1" } ] } }
```

In the Bridge app, **Add input**, **PLC or industrial gear**, **BACnet device**.

## Reaching the Device

The address is the device's IP address, with `:port` when it is not 47808. The gateway sends to that address only: it does not broadcast Who-Is, so it needs no BBMD and makes no traffic on the rest of the network.

A device on MS/TP (RS-485) behind a BACnet router is not reached yet: the gateway talks to BACnet/IP devices directly.

`device_id`, when given, is the device's instance number. The gateway reads that device's name when it connects, and calls the device down, with "check its device_id", when it answers as another device. Without it, the gateway asks with the wildcard instance, which every device answers to.

The gateway's own UDP port is any free one, unless `local_port` says otherwise. A few devices answer only to port 47808; give `local_port=47808` for them, and know that only one program on the computer can have it.

## Sources

A source is an object, and the property to read when it is not the present value:

| Source | What it is |
|---|---|
| `AV3`, `av:3`, `AV 3` | Analog value 3's present value |
| `analog-value:3`, `ANALOG_VALUE 3` | The same, by the type's full name |
| `AI1`, `AO2`, `BI1`, `BO1`, `BV4`, `MI1`, `MO1`, `MV2` | Analog, binary and multistate inputs, outputs and values |
| `2:3` | Object type 2 (analog value) by number |
| `AI1.units`, `AI1.high-limit` | Another property of the object |
| `AV1.priority-array[8]` | One element of an array property |
| `device:1001.object-name`, `schedule:1` | Any other object type, by name |

Short names (`AI`, `AO`, `AV`, `BI`, `BO`, `BV`, `MI`, `MO`, `MV`) and full names in any style (`analog-value`, `analogValue`, `ANALOG_VALUE`) both work. A property is named the same ways, or by number.

## Types

The device types every value, so a point's `type` may be left out. An analog object's present value comes through as a float, a binary one's as a bool, a multistate one's as an integer from 1. Other properties come through as their own types: a bit string as an array of bools, a list as an array. `order`, `bcd16` and `bcd32` belong to register devices, and a BACnet point refuses them. A point on a binary object's present value must be `bool`.

## Writes and Priorities

A present value is commanded at a priority, 1 the highest and 16 the lowest. The gateway writes at `priority` (16 when left out): a scheduler or an operator at a higher priority wins over it, and it wins over anything lower. A set of null gives the priority back (relinquishes it), so the object goes back to the next command, or to its relinquish default when none is left; a point with `scale` refuses null, as it takes only numbers. An event or stream with no value, or a null one, writes nothing: only a set relinquishes. Other properties are written without a priority.

A write goes in the object's own type: a real for an analog object, enumerated for a binary one, unsigned for a multistate one. An input's present value is the field's, and the device refuses a write to it (unless the input is out of service); the gateway says why, "the device does not let it be written". A number past the largest a REAL holds is refused rather than written as infinity, and NaN is never taken as true. A device that sends NaN or infinity for a reading (a sensor with nothing to say often does) makes that point bad, "the device sent no number".

## Status Flags and Quality

With `status_flags` on (the default), the present value of each analog, binary and multistate object is read with its object's Status_Flags, polled or sent by COV alike, and they say how far to trust it:

| Flag | The point |
|---|---|
| fault | bad, "the device reports a fault": the sensor is open, shorted or unreliable |
| out of service | read, but in doubt, "out of service": the value is set by hand, not by the field |
| overridden | read, but in doubt, "overridden at the device": a hand switch or a local panel holds it |
| in alarm | good: an alarm is not a doubt about the value |

A bad point keeps its last value and says why in `_quality`. A value in doubt is published, with the reason in `_quality`, and `_status` counts it in `uncertain`, apart from the points not read.

## Changes of Value

With `cov=true`, the gateway subscribes to each object (SubscribeCOV) instead of reading it every `interval_ms`, and the device sends each change. A subscription lasts `cov_lifetime_s` (300 seconds) and is renewed at half that, so a device that restarts is subscribed again within the lifetime. A device that refuses an object's subscription makes that object's points bad, with the device's reason, and the rest keep coming; it is asked again at each renewal. Many devices have room for only so many subscriptions from one client (64 is common): past that they refuse with "no space", and those points stay bad until `cov` is off or fewer points are read.

A device that sends changes is asked nothing between renewals, so the gateway asks it its name every ten seconds: one that goes away is down within that. After a write, the point is read back: a device sends no change for a write a higher priority overrides, so the router shows what the object holds, not what was written. A gateway that falls behind the device's notifications reads every point afresh, and stays connected. With COV on, every point must be an object's present value; read other properties with COV off.

## How It Reads

Each poll group is read with ReadPropertyMultiple, `batch` objects (20) to a request. A device that does not take ReadPropertyMultiple, or answers that the request is too big for it, is asked one property at a time from then on. A property the device refuses is bad alone, with the reason in `_quality`, and the rest of the request comes through. A request is tried `retries` times (1) more, each waiting `timeout_ms` (3000).

## Options

| Option | Default | Meaning |
|---|---|---|
| `points` | required, or `points_csv` | The points, as a JSON array (see [Points](industrial.md#points)). With `clasp bridge`, `-o points=@file.json` reads them from a file. |
| `points_csv` | none | The points as CSV text with a header row. `-o points_csv=@points.csv` reads a file. |
| `namespace` | `/bacnet` | Where the points live |
| `device_id` | none | The device's instance number, checked when it connects |
| `priority` | 16 | The priority writes command a present value at, 1 to 16 |
| `interval_ms` | 1000 | How often the default group is read |
| `groups` | none | More poll groups, as `{"fast": 100, "slow": 10000}` |
| `writes` | false | Let writes reach the device |
| `cov` | false | Subscribe to changes of value instead of polling |
| `cov_lifetime_s` | 300 | How long a COV subscription lasts before it is renewed, 10 or more |
| `status_flags` | true | Read Status_Flags with each present value, for its quality |
| `batch` | 20 | Objects in one ReadPropertyMultiple |
| `local_port` | 0, any | The gateway's own UDP port |
| `interface` | `0.0.0.0` | The local address to send from |
| `timeout_ms` | 3000 | How long to wait for an answer |
| `retries` | 1 | How many more times to send a request that got no answer |

The address is `host` or `host:port`; the port is 47808 if left out.

## When Something Is Wrong

- **`_status` says `down`, "the device does not answer"**: nothing answered at the address and port. Check both, that UDP 47808 is open on the way, and whether the device answers only to port 47808 (`local_port`).
- **"device 1001: ...: check its device_id"**: a device answered, but not as that instance.
- **A point is bad, "no such object on the device"**: the object's type or instance is wrong. Browse the device.
- **"the object has no such property"**: the property is not one this object has.
- **"the device reports a fault"**: the object's own fault flag is set; look at its Reliability on the device.
- **A write is refused, "the device does not let it be written"**: the object is an input, or the property is read only.
- **"the device says the value is out of range"**: a multistate value past its number of states, or a value the device's limits refuse.
- **"the device refused a COV subscription"**: the device does not take COV for that object, or has no subscriptions free. Turn `cov` off for it.
- **Any other refused write**: `_status.last_write.why` says which rule refused it (the point is read only, writes are off, not armed, or out of range).
