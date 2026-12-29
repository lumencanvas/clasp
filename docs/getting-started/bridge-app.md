---
title: The Bridge App
description: Patch MIDI, OSC, DMX, Art-Net, sACN, MQTT, WebSocket and HTTP gear together on a desktop patchbay
order: 4
---

# The Bridge App

The CLASP Bridge is a desktop app for macOS, Windows and Linux. It is a patchbay: what sends goes on the left, what receives goes on the right, and a cable between two jacks carries a signal from one to the other, shaped on the way. Every device meets on the **Studio**, a CLASP router the app runs for you, so apps that use a CLASP library can join the same patch.

## A first patch with no gear

1. Open the app. It starts a Studio on `ws://localhost:7330`.
2. Press **Try it with test signals**. A slow wave, a fast wave and a beat run into two addresses on the Studio, `/demo/level` and `/demo/pulse`.
3. Click a cable. The inspector shows what comes in, what goes out and the curve between them.

Any CLASP client on this computer can now read those values:

```javascript
import { ClaspBuilder } from '@clasp-to/core'

const clasp = await new ClaspBuilder('ws://localhost:7330').withName('reader').connect()
clasp.on('/demo/**', (value, address) => console.log(address, value))
```

## Adding a device

Press **Add input** or **Add output** and pick what it is: an instrument or controller (MIDI), an app or tablet (OSC), a lighting desk (Art-Net or sACN), a sensor (MQTT), a web page or script (WebSocket), a webhook (HTTP), lights on the network or on a USB interface, a music app, a visuals app, or something on the Studio. The setup sheet has sensible settings; name the device the way you would say it out loud.

Each device gets its own namespace, such as `/osc/phone-touchosc`, so a cable reaches that device and no other of the same kind.

### PLCs and industrial gear

**PLC or industrial gear** first asks what the device is: a Siemens S7 PLC, a Mitsubishi MELSEC PLC, an Omron PLC, an Allen-Bradley controller, a Modbus device (on the network or a serial line), an OPC UA server, a BACnet device, a KNX bus, an IEC 104 outstation, a CAN bus (with its DBC file), a J1939 vehicle bus, a CANopen network, M-Bus meters, a Beckhoff TwinCAT PLC, a Sparkplug B broker, CNC machines through their MTConnect agent, or OPC UA PubSub publishers. The sheet then takes its address, the few settings its protocol needs (rack and slot, a MELSEC PLC's port and code, a unit id, a security policy), how often it is read, and its points.

- **Points** are the values to read: a name and where it is on the device (`DB1.DBD4`, `Line_Speed`, `40001`, `ns=2;s=Temp`, `AV3`, `1/2/3 9.001`). Type them, paste a tag list (a TIA Portal tag table, a Studio 5000 tag export and an ETS group address export read as they are), or, for an OPC UA server, a Logix controller, a BACnet device, an M-Bus or a CANopen network, press **Browse** and pick them from what the device holds. Each point becomes a jack on the card, with its range and unit, so cables run to it at once. A Sparkplug broker needs no points: its edge nodes say theirs, and **Listen** turns the metrics into jacks. Nor does an MTConnect agent, which describes every machine's data items; it only reads. Nor do OPC UA PubSub publishers: give where they send (a multicast group, 239.0.0.1 unless told, or an MQTT broker), and every field heard comes in, named by its metadata; **Listen** keeps the ones you want as jacks. It only reads.
- **Let cables write to it** is off until you turn it on. With it off nothing is ever written to the device. With it on, only points made `readwrite` (or `write`) take values from cables, and the device shows under Outputs too.
- The card says how the device is doing: connecting, reading so many points, points the device refused (hover a point for why), a refused write, or that the device does not answer.

A PLC device opened from a patch file always comes in with its writes off, and its password is never saved in the file. The gateways and their options are the same as `clasp bridge` runs: see [Industrial Gateways](../protocols/industrial.md).

### Zigbee, Z-Wave and LoRaWAN

**Zigbee, Z-Wave or LoRaWAN** asks which program runs the network: Zigbee2MQTT, Z-Wave JS UI, ChirpStack or The Things Stack. The sheet takes the broker it publishes to (for The Things Stack, the cluster, such as `mqtts://eu1.cloud.thethings.network`, the application's username and an API key) and the program's few settings, such as Zigbee2MQTT's base topic or Z-Wave JS UI's prefix. There are no points to give: the devices come from the program's device list, or with their first uplink on LoRaWAN, and **Listen** keeps the ones you want as jacks.

With **Let cables write to it** on, a cable switches or dims a Zigbee bulb, sets a Z-Wave thermostat, or queues a LoRaWAN downlink. The card counts the devices and how many are offline, and names the program when it says it is offline. See [Zigbee2MQTT](../protocols/zigbee2mqtt.md), [Z-Wave JS UI](../protocols/zwave-js-ui.md) and [LoRaWAN](../protocols/lorawan.md).

## Jacks

A jack is one control or one target: a fader, a pad, a DMX channel, a MIDI CC, a topic.

- **Inputs:** press **Listen** on the device, then move the controls. Whatever moves shows up with a suggested name and kind; keep the ones you want. You can also type an address.
- **Outputs:** press **Add a target** and say where: a DMX channel and universe, a MIDI channel and number, or an address. **How many** adds a row of them at once (eight dimmers, sixteen pads).

Each jack has a kind, shown by its color: **Value** (a level that holds), **Hit** (a moment: a pad, a cue), **Flow** (a stream of samples), **Move** (a gesture with a start and an end) and **Clip** (a timeline). They map to CLASP's Param, Event, Stream, Gesture and Timeline signals.

## Cables and shaping

Click an input jack's port, then an output jack's port. The cable starts with the two jacks' ranges mapped onto each other: a MIDI knob (0 to 127) to a dimmer (0 to 255) covers the whole dimmer.

Click the cable to shape it:

| Setting | What it does |
|---|---|
| Range | Which part of the input maps to which part of the output |
| Feel | The curve: linear, ease in, ease out, S-curve, snap up, ease down |
| Smooth | Softens jumps over time, the same for a fast or slow source |
| Flip | Runs the range backwards |
| Make it a switch | On above a threshold, off below |
| Limit | Keeps the output between a floor and a ceiling |

In **Pro** mode a cable also has a rate cap, an expression such as `round(value * 8) / 8`, and **Under the hood**: the same cable written as `@clasp-to/core` code, to copy into your own app. Expressions are arithmetic only (operators, `sin`, `clamp`, `lerp` and the like); nothing in them can run other code.

A hit cable lands as the top of the target's range, and a release (a note off, a 0) as the bottom.

## The Studio

Click the Studio chip at the top to change it.

- **Run it on this computer:** name and port. **Let other computers join** listens on every network interface; leave it off and only apps on this computer can reach it. **Ask for a code** makes every app send a code to join; the app makes a strong one, and its own devices use it. The code stays masked on screen: **Show** and **Copy** sit next to it.
- **Join one elsewhere:** the address of a router or relay (`ws://` or `wss://`) and its code, if it asks for one. Every device moves to it. If the join fails, the sheet says whether it wants a code, did not take the one given, or does not answer, and the Studio stays where it was.

A Studio on this computer runs on the CLASP relay the app bundles, so the sections below the code have the relay's options, each in plain words:

- **Rules and access:** run the rules of the Rules page and the access settings of the Access page. With access on, apps sign in on the port shown (the Studio's port plus 20), and you choose whether people can sign up or join as guests. Running access needs a code.
- **MQTT and OSC gear:** let MQTT clients (such as ESP32 boards) and OSC apps join the Studio directly, on their own ports and under an address prefix. Neither has passwords here: anyone who can reach those ports can send. They listen where the Studio does, so boards on the network reach them only with **Let other computers join** on; the section then shows the server and port to set on the board, and where a topic such as `home/temp` arrives (`/mqtt/home/temp`).
- **Memory:** whether values stay until changed or are forgotten after a while, whether they survive a restart, and a journal of every change, on this computer or in DefraDB.
- **Limits:** messages a second per app (none by default, as a lighting universe sends more than a public relay allows) and apps at once.
- **Network:** QUIC, with a certificate and key, and the web pages allowed to sign in.
- **Console:** the [CLASP Console](../deployment/console.md) on `http://127.0.0.1:7380`, with the one-time link that makes its first admin.
- **Join a hub:** share state with a Studio or relay elsewhere.
- **Health and metrics:** `/healthz` and Prometheus `/metrics` for monitoring tools.

A build without the relay (a source checkout that has not built `deploy/relay`) runs the Studio on the bundled router, with the options above the code only.

## Saving and opening patches

The folder and disk buttons open and save a **patch file**: one readable JSON file with the devices, their jacks, the cables and their shaping. Passwords and codes are never written to it; the app asks for them again when you open the file. Live values and status are not stored either. Opening a file adds devices only, with the settings a device has: a file cannot start a router or change the Studio, so a patch from someone else is safe to open.

## Pro pages

**Pro** at the top shows each address on the jacks and adds a bar of tools: **Routes** (pattern routes for what one cable cannot say, such as every address under a path), **Rules**, **Access**, **Send** (put a value on the Studio, or send one straight out of a device, and see how each device is doing), **Monitor** (every message in order), **Logs** and **Export** (this setup as command lines: the relay command the Studio runs and a `clasp bridge` command for each device, with codes and passwords left out).

**Rules** run on the Studio with no app open: when an address changes, goes over or under a level, an event fires, or every few seconds; only if other values say so; then set a value, pass the value on (scaled, kept in a range, flipped or as one of two values), send an event or wait. Each rule reads as a sentence. The page saves and opens the relay's [rules file](../reference/rules-schema.md), so rules written here run on any relay given `--rules`, and rules written for a relay open here.

**Access** is for apps people sign in to: the scopes every signed-in app gets (`write:/chat/user/{userId}/**` lets each person write only their own part), checks on writes, what each app sees when it joins, fields to hide, and limits on sign-in tries. It is the relay's app config: the page saves it for any relay given `--app-config`, and opens one written for a relay, such as the chat app's.

## Lights on the same computer as a desk

**Lights on the network** sends Art-Net from a free port, so a **Lighting desk** input can keep port 6454 on the same computer. It broadcasts to `255.255.255.255:6454` by default: put your node's address in **Output Address** to send to it alone.

## Next steps

- [TouchOSC to Lights](../protocols/touchosc-to-lights.md): the same patch with the command line
- [Protocol Bridges Overview](../protocols/README.md): every option of every bridge
- [Signals](../core/signals.md): Param, Event, Stream, Gesture and Timeline
