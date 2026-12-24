---
title: TouchOSC to Lights
description: Step by step, from a fader on a phone to a light over Art-Net
order: 11
---

# TouchOSC to Lights

This page takes you from a fader in TouchOSC on a phone to a light on an Art-Net node. Each step ends with a check, so if something does not work you know where to look. You type commands into a terminal, but you do not write any code.

## How it fits together

```
TouchOSC --> OSC bridge --> relay (with a rule) --> Art-Net bridge --> Art-Net node --> light
```

- The **relay** is the hub. Every value has an address there, such as `/osc/1/fader1`.
- The **OSC bridge** puts what TouchOSC sends into the relay, under `/osc`.
- The **Art-Net bridge** sends out to the lights what is set in the relay under `/artnet`.

**The two bridges do not talk to each other.** The OSC bridge knows nothing about lights, and the Art-Net bridge ignores `/osc`. A **rule** in the relay connects them: "when fader 1 changes, set channel 1".

The rule also scales the value. TouchOSC sends 0 to 1; a light wants 0 to 255. Without scaling, a full fader gives level 1, which looks like off.

## What you need

- A computer, and a phone or tablet with TouchOSC, on the same network.
- The `clasp` command and the CLASP relay. The relay must have the `rules` feature. Its Docker image has it. From the source code, build it with `cd deploy/relay && cargo build --release --features rules`; the program is then `deploy/relay/target/release/clasp-relay`.
- An Art-Net node and a light, or a program on another computer that shows Art-Net. You can do steps 1 to 4 without them.
- Two IP addresses: your computer's (in its network settings) and the node's (on its display or in its manual). The examples use `192.168.1.10` for the computer and `192.168.1.50` for the node. Put in your own.

Every command below keeps running, so give each one its own terminal window. Ctrl+C stops it.

## Step 1: start the relay with the rule

Save this as `lights-rules.json`:

```json
{
  "rules": [
    {
      "id": "fader1-to-channel1",
      "trigger": { "type": "on_change", "pattern": "/osc/1/fader1" },
      "actions": [
        {
          "type": "set_from_trigger",
          "address": "/artnet/0/1",
          "transform": { "type": "scale", "factor": 255, "offset": 0 }
        }
      ]
    }
  ]
}
```

`/artnet/0/1` is universe 0, channel 1. Then, in the same folder:

```bash
clasp-relay --host 127.0.0.1 --rules lights-rules.json
```

`--host 127.0.0.1` means only programs on this computer can reach the relay, which is all this setup needs.

**Check:** the relay prints `Rules engine: 1 rule(s) from lights-rules.json`. If it says it was built without the rules feature, or does not know `--rules`, see "What you need".

## Step 2: watch the values

In a second terminal:

```bash
clasp sub '/**'
```

**Check:** it prints `Subscribed to /**`. Leave it open: every value that changes shows up here.

## Step 3: start the OSC bridge and connect TouchOSC

In a third terminal:

```bash
clasp bridge -b osc -a 0.0.0.0:9000
```

In TouchOSC, open the connection settings, choose **OSC**, and set:

| Setting | Value |
|---|---|
| Connection | UDP |
| Host | your computer's IP address, for example `192.168.1.10` |
| Send port (Port outgoing) | `9000` |
| Receive port (Port incoming) | leave as it is |

Use a fader that sends to `/1/fader1` with a range of 0 to 1. Layouts differ: the next check shows the address yours sends.

**Check:** move the fader. The window from step 2 shows two lines for each move, the fader and the result of the rule:

```
/osc/1/fader1 0.5
/artnet/0/1 127.5
```

- **Nothing appears:** check the IP address and port in TouchOSC, that both devices are on the same network, and that the computer's firewall allows UDP port 9000.
- **Only an `/osc/...` line appears:** your fader has another address. Put the address you see in the rule's `pattern`, and restart the relay and then the bridges.

## Step 4: start the Art-Net bridge

In a fourth terminal, with your node's IP address:

```bash
clasp bridge -b artnet --output 192.168.1.50:6454
```

**Check:** it prints `Forwarding /artnet/** between the bridge and the router`. If it says the address is in use, other Art-Net software is running on this computer. Close it, or add `-a 0.0.0.0:6455` to listen on another port.

## Step 5: light

First test the light without TouchOSC:

```bash
clasp pub /artnet/0/1 255
clasp pub /artnet/0/1 0
```

**Check:** the light's first channel goes full, then off. If it does not, the problem is after the relay:

- The node's IP address and its universe. Many devices count universes from 1, so their universe 1 is CLASP's `/artnet/0`.
- The light's start address. A light at address 10 listens from `/artnet/0/10`.
- What channel 1 does on your light. On many fixtures it is the dimmer; on others it is red, or the light needs a dimmer channel up as well.

Now move the fader. The light follows.

## More faders

Add one rule per fader to the `rules` list, each with its own `id`, `pattern` and `address`, with a comma between rules. Restart the relay, then the bridges, to load them.

## The same in the Bridge app

The app has its own router, and **signal routes** do the job of the rule:

1. Add a router, then an **OSC** connection on port 9000.
2. Add an **Art-Net** connection. Put the node's address, such as `192.168.1.50:6454`, in **Output Address**. Left empty, the connection only receives.
3. Add a signal route from OSC `/osc/1/fader1` to Art-Net universe 0, channel 1, with a **Scale** transform from 0-1 to 0-255.

The **Lighting Console** preset sets this up for faders 1 to 4. It listens for OSC on port 8000 and sends Art-Net to `127.0.0.1` (this computer): edit the Art-Net connection and put your node's address in Output Address. Routes run only while the app is open.

To use a router on another machine, such as a relay in the venue, press **+ REMOTE** and enter its address and, if it asks for one, its token. Each connection uses the router you choose in its form and no other: while that router is unavailable the connection shows an error and waits for it.

## Next Steps

- [OSC Bridge](osc.md) and [Art-Net Bridge](artnet.md): every option
- [DMX Bridge](dmx.md): a USB DMX interface instead of an Art-Net node
- [Protocol Bridges Overview](../protocols/README.md)
