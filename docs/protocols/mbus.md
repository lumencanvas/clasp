---
title: M-Bus Gateway
description: Read wired M-Bus meters (heat, water, gas and electricity meters, heat cost allocators) as CLASP params, each quantity in one unit, through a level converter or an M-Bus gateway
order: 25
---

# M-Bus Gateway

Read the meters on a wired M-Bus (Meter-Bus, EN 13757-2 and -3) as CLASP params. M-Bus is how district heating, building and utility meters are read: heat meters, water and gas meters, electricity meters and heat cost allocators, up to 250 of them on two wires that also power them. The gateway is the bus's master. It reads each meter in turn, by its primary address or by the identification number printed on it, takes every telegram of the meter's data, and turns each quantity into one unit: energy in kWh, volume in m³, temperatures in °C, whatever unit the meter sends. How points, status, quality and poll groups work is the same for every industrial protocol and is described in [Industrial Gateways](industrial.md). This page covers what M-Bus adds. Meters are only read here: a point that is written is refused.

## Quick Start

With a USB M-Bus level converter on `/dev/ttyUSB0` and a heat meter at primary address 5:

```bash
clasp bridge -b mbus -a /dev/ttyUSB0 -o namespace=/plant \
  -o 'points=[{"name":"heat","source":"5 energy"},{"name":"supply","source":"5 flow temperature"},{"name":"return","source":"5 return temperature"}]'
```

`/plant/heat` is the meter's energy in kWh, read once a minute. For an M-Bus gateway on the network, or a converter behind a serial server such as ser2net in raw TCP mode, give `tcp://host:port` as the address.

To find the meters first, look through the bus. A search finds every meter by its identification number, and a meter lists its records, each with the source that reads it:

```bash
clasp bridge -b mbus -a /dev/ttyUSB0 --browse search
clasp bridge -b mbus -a /dev/ttyUSB0 --browse 12345678
clasp bridge -b mbus -a /dev/ttyUSB0 --browse 12345678 --as-csv > points.csv
```

To try it without a bus, run the simulated bus that comes with the crate. It has four meters behind a gateway on a TCP port: a heat meter, a water meter, a gas meter reporting an error, and a heat meter that counts in GJ and has no primary address.

```bash
cargo run -p clasp-industrial --example mbus_sim --features mbus
clasp bridge -b mbus -a tcp://127.0.0.1:4003 -o slack_ms=20 -o 'points=[{"name":"heat","source":"1 energy"}]'
```

On a relay with the `bridges` feature, add the same gateway on the console's **Bridges** page (pick **M-Bus meters**). There, **Browse the bus** searches for meters and lists their records to pick from. In the Bridge app, go to **PLC or industrial gear**, then **M-Bus meters**.

## Meters

| Meter | Meaning |
|---|---|
| `5` | The meter at primary address 5, as set on the meter or with its maker's software (1 to 250) |
| `12345678` | The meter whose identification number is 12345678: its secondary address, printed on it. It is selected first, then read |
| `254` | Whichever meter answers. Only for a bus with one meter on it |

A meter fresh from the factory is at primary address 0, and every meter not set up answers there, so 0 is refused: use the identification number, which needs no setup. Eight digits are always an identification number.

## Sources

A source is the meter, then what to read of it.

| Source | Meaning |
|---|---|
| `5 energy` | Meter 5's energy record with no storage, tariff or subunit: the reading now |
| `5 volume storage 1` | The volume in storage 1, on most meters the reading on the last due date |
| `5 power maximum` | The highest power, as the meter keeps it |
| `5 energy tariff 2` | Energy counted under tariff 2 |
| `5 flow temperature`, `5 return temperature`, `5 temperature difference` | A heat meter's temperatures |
| `5 volume flow`, or `5 flow` | The flow now |
| `5 date and time`, or `5 time` | The meter's clock, as an ISO 8601 string |
| `5 record 3` | The fourth record the meter sends, counted from 0 as libmbus counts, for a record the words do not single out |
| `5 status` | The meter's status as a map: `application` (ok, busy, error or abnormal), `power_low`, `permanent_error`, `temporary_error`, `manufacturer` and `code` |
| `5 meter` | Who the meter is: `id`, `manufacturer`, `medium`, `version`, `address` and `access` |

The words after the meter are the record's quantity, as the M-Bus standard names it, then what tells two records of it apart, in this order: modifiers such as `backward` or `average`, then `maximum` or `minimum` (`max`, `min`), then `storage N`, `tariff N` and `subunit N`. Case and separators do not matter, so `flow_temperature` and `Flow-Temperature` are `flow temperature`. Browse shows each of a meter's records with the source that reads it. A meter that sends its data in more than one telegram is read to the last one at every poll, so a record in a later telegram is a source like any other.

A point's `type` is optional. A quantity in a unit is a float. A whole number the meter sends without a unit, such as a fabrication number or error flags, is an integer. Give an integer type to round a value, or `bool` for one that is on when not 0. A record of text, a date or bytes is a string.

## Units

Each quantity is turned into one unit, whatever the meter sends it in, so meters of different makes read alike:

| Quantity | Unit |
|---|---|
| Energy | kWh, from Wh, MWh, J, kJ, MJ, GJ or calories |
| Volume | m³, from litres, ft³ or US gallons |
| Power | kW |
| Volume flow | m³/h |
| Mass, mass flow | kg, kg/h |
| Flow, return and external temperature | °C |
| Temperature difference | K |
| Pressure | bar |
| Operating time, on time | h |
| Other durations | s |
| Voltage, current, frequency | V, A, Hz |
| Reactive and apparent energy and power | kvarh, kVAh, kvar, kVA |

Give a point a `unit` of the same quantity for another one: `MWh` or `GJ` for energy, `l` for volume, `°F` for a temperature. A unit of another quantity is refused when the bridge is made. Units the meter sends that are no quantity's, such as heat cost allocation units, are passed on as they are.

## Quality

A reading is uncertain, with its value, when the meter's status says something is wrong: a permanent or temporary error, or an application error or abnormal state. `_quality/<point>` says which, such as "the meter reports a temporary error". The `status` and `meter` points are never uncertain: they are what says so.

A reading is bad, with no value, when:

- the meter does not answer ("meter 9 does not answer: heard nothing"), or two answer at once ("heard garbled");
- the meter flags the record itself ("the meter flags the record: data error");
- the record holds no number: BCD digits that are not digits, or a date the meter has not set;
- the meter sends no such record ("meter 5 sends no energy storage 2 record").

## Searching

A search asks for every identification number with wildcards, one digit at a time, as M-Bus has meters do: no answer means no meter there, an acknowledgement means one, and a garbled answer means several, so the search takes the next digit. It takes a few seconds for each meter, and a bus of fifty meters takes minutes. A look through the console or the Bridge app must answer within 30 seconds, so a search goes in steps of about 20 seconds. Each step lists the meters it found, then **Search on**, which goes on from where it stopped. On the command line, `--browse 'search 412'` goes on from numbers starting 412.

Two meters with one identification number are listed as several meters at that number: give each a primary address and use that.

A bus has one master. While a bridge is running on a bus, a look through it finds the port taken, or the gateway closing the connection: stop the bridge to look.

## Options

| Option | Default | Meaning |
|---|---|---|
| `interval_ms` | 60000 | How often the meters are read |
| `baud` | 2400 | The bus's speed: 300, 600, 1200, 2400, 4800, 9600, 19200 or 38400. Most meters run at 2400 |
| `slack_ms` | 50, or 300 over TCP | Time added to every wait for a reply, for converters and gateways that add delay of their own |
| `retries` | 2 | How many times a request with no valid reply is sent again |

A serial port is opened at 8 data bits, even parity and 1 stop bit, as M-Bus is. The gateway reads its meters in turn, about a second each at 2400 baud. A meter on a battery may allow only so many reads a day: read it once a minute or slower, and put meters to read less often in a [poll group](industrial.md) of their own.

## When Something Is Wrong

- **No meter answers**: the converter does not power the bus (check its power and the bus wiring), the speed is not the meters' (try 2400, then 300 and 9600), or another master is on the bus.
- **A meter answers only now and then**: raise `slack_ms`, more so through a gateway on the network. A long bus at 9600 baud may need 2400.
- **"heard garbled"**: two meters have the same primary address, or `254` was used on a bus with more than one meter. Use their identification numbers.
- **A meter cannot be reached at its address**: it is at 0, as it came from the factory. Use its identification number.
- **"sends no ... record"**: the meter does not send that record, or sends it under other words. Browse the meter to see its records and their sources.
- **"the meter sends its records encrypted"**: the meter encrypts its data, and the gateway takes no keys.

What is not done yet: wireless M-Bus, encrypted telegrams, setting a meter's primary address or clock, switching a meter's speed, selecting which of a meter's readouts it sends, and telling apart two meters that share one identification number.
