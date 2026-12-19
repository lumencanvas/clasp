---
title: Why CLASP
description: The problem CLASP solves, how it compares, and who it is for
order: 1
---

# Why CLASP

A lighting desk speaks Art-Net, a tablet sends OSC, a keyboard sends MIDI, sensors publish to MQTT and the control page is a browser. Each pair that has to work together needs its own adapter, and each adapter has to answer the same questions again: what is the current value, who may change it, and what happens when two people move the same fader?

CLASP answers them once. Every device and app connects to one relay and shares values at named addresses. Each protocol needs one bridge, whatever is on the other side.

## What you get

**Current values.** The relay remembers the last value of every param and gives it to a client the moment it subscribes. A page opened in the middle of a show starts in the right state.

**Signal types.** A fader position, a button press and a motion sensor need different treatment when the network is busy. CLASP has a type for each, so a slow client skips old fader positions and is told when it has missed a cue. See [Signals](../core/signals.md).

**Bridges.** OSC, MIDI, Art-Net, sACN, DMX, MQTT, HTTP and WebSocket. A [rule](../server/rules.md) says which address drives which, for example a MIDI knob that sets an Art-Net channel. No code is needed. See [Protocols](../protocols/README.md).

**Shared control without surprises.** The last write wins by default. A client can lock an address while it holds it, or write only if nobody else has changed the value first. See [State](../core/state.md).

**Timing.** Clients agree on the relay's clock, and a bundle can be scheduled so that several changes happen together. See [Timing](../core/timing.md).

**Access control.** Tokens carry read and write scopes such as `write:/lights/**`. An app config decides what users and guests may do, without code. See [Auth](../auth/README.md).

**Room to grow.** Several relays can act as one [cluster](../deployment/cluster.md), and separate sites can be [federated](../server/federation.md).

## How it compares

| | Choose it when | CLASP adds |
|---|---|---|
| **OSC** | Two programs on one network already speak it | Current values, access control, delivery over the internet, browsers |
| **MQTT** | You have very many small devices, or need redelivery (QoS 1 and 2) | Typed signals, locks and revisions, scheduled changes, bridges to stage protocols |
| **Your own WebSocket server** | One app with a message format you fully control | Wildcards, state for late joiners, auth, clients in several languages |
| **Kafka, NATS JetStream** | Every message must be kept and processed | Low latency shared state for people and devices |

CLASP does not replace these protocols. Your gear keeps speaking OSC or MQTT, and CLASP connects it.

## Who it is for

- **Shows and installations**: tie OSC, MIDI and lighting together, with a web page for control.
- **Multiplayer pages and collaborative tools**: shared state, presence and late joiners without writing a server.
- **Sensors and home setups**: MQTT devices, dashboards and rules, all on your own network.

It is not for safety functions, and it does not redeliver messages a client missed. Read [Limits](limits.md) before you decide.

## Next

- [Getting Started](../getting-started/README.md)
- [Architecture](architecture.md)
- [Security Model](security-model.md)
