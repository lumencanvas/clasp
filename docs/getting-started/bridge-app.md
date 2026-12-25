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

- **Run it on this computer:** name and port. **Let other computers join** listens on every network interface; leave it off and only apps on this computer can reach it. **Ask for a code** makes every app send a code to join; the app makes a strong one, and its own devices use it.
- **Join one elsewhere:** the address of a router or relay (`ws://` or `wss://`) and its code, if it asks for one. Every device moves to it.

## Saving and opening patches

The folder and disk buttons open and save a **patch file**: one readable JSON file with the devices, their jacks, the cables and their shaping. Passwords and codes are never written to it; the app asks for them again when you open the file. Live values and status are not stored either.

## Pro pages

**Pro** at the top shows each address on the jacks and adds a bar of tools: **Routes** (pattern routes for what one cable cannot say, such as every address under a path), **Rules**, **Access** (tokens and scopes), **Send** (send a test signal), **Monitor** (every message in order), **Logs** and **Export** (this setup as command lines).

## Lights on the same computer as a desk

**Lights on the network** sends Art-Net from a free port, so a **Lighting desk** input can keep port 6454 on the same computer. It broadcasts to `255.255.255.255:6454` by default: put your node's address in **Output Address** to send to it alone.

## Next steps

- [TouchOSC to Lights](../protocols/touchosc-to-lights.md): the same patch with the command line
- [Protocol Bridges Overview](../protocols/README.md): every option of every bridge
- [Signals](../core/signals.md): Param, Event, Stream, Gesture and Timeline
