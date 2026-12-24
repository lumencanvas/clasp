---
title: CLASP
description: Real-time signal router and protocol bridge
order: 0
---

# CLASP

CLASP shares live state and events between apps and devices. Clients in JavaScript, Python and Rust connect to one relay, write values to addresses such as `/lights/desk/brightness`, and subscribe to the ones they need. Bridges connect OSC, MIDI, MQTT, DMX, Art-Net, sACN, HTTP and WebSocket to the same addresses.

## Quick Install

```bash
npm install @clasp-to/core
```

```javascript
import { ClaspBuilder } from '@clasp-to/core';

const client = await new ClaspBuilder('ws://localhost:7330')
  .withName('My App')
  .connect();

client.set('/lights/brightness', 0.8);
client.on('/lights/*', (value, address) => console.log(address, value));
```

## Features

| Category | Details |
|---|---|
| **Protocol Bridges** | OSC, MIDI, MQTT, DMX, Art-Net, sACN, HTTP, WebSocket |
| **Signal Types** | Param, Event, Stream, Gesture, Timeline; event replay for resumable subscriptions |
| **Transforms** | 18 built-in types in the Bridge app; custom WASM modules via LensVM on the relay (`--lenses`) |
| **State Management** | Revisions, conflict resolution, late-joiner sync |
| **Auth** | CPSK tokens, Ed25519 capability delegation, entity registry |
| **Server Features** | Rules engine, journal persistence, app config |
| **DefraDB Integration** | P2P state, distributed config, Zanzibar-style access control |
| **Deployment** | Clustering over NATS, federation, discovery, Docker, cloud |

## Start Here

| Goal | Link |
|---|---|
| New to CLASP? | [Getting Started](getting-started/README.md) |
| Is it right for my project? | [Limits](concepts/limits.md) and [Why CLASP](concepts/why-clasp.md) |
| Connecting TouchOSC to lights? | [TouchOSC to lights](protocols/touchosc-to-lights.md) |
| Building a client? | [JavaScript SDK](sdk/javascript.md) / [Python SDK](sdk/python.md) / [Rust SDK](sdk/rust.md) |
| Deploying to production? | [Relay Server](deployment/relay.md) |
| Scaling past one relay? | [Scaling and Tuning](deployment/scaling.md) / [Running a Cluster](deployment/cluster.md) |
| Adding P2P persistence? | [DefraDB Integration](defra/) |
| Understanding the protocol? | [Architecture](concepts/architecture.md) |
| Using a coding assistant? | Give it the [LLM Reference](reference/llm-reference.md) |
| Upgrading from 4.x? | [Upgrading to 5.0](reference/upgrading-to-5.0.md) |

## Choose Your Path

**Web / Desktop Developer**
SDK guide -> State management -> Auth tokens. Start with the [JavaScript SDK](sdk/javascript.md), learn [state operations](core/state.md), then configure [auth](auth/README.md).

**Creative / Live Performance**
Connect your tools, bridge protocols, deploy. Start with [Two Browser Tabs](getting-started/two-browser-tabs.md) or [First Connection](getting-started/first-connection.md), set up [Protocol Bridges](protocols/README.md), then [deploy](deployment/relay.md).

**IoT / Embedded**
Lightweight clients, automatic discovery, multi-site federation. Start with the [Embedded SDK](sdk/embedded.md), configure [Discovery](server/discovery.md), then set up [Federation](server/federation.md).

**DevOps / Deployment**
Run, secure, and scale CLASP infrastructure. Start with the [Relay Server](deployment/relay.md), containerize with [Docker](deployment/docker.md), tune the host with [Scaling and Tuning](deployment/scaling.md), run several relays as a [cluster](deployment/cluster.md), then follow the [Production Checklist](deployment/production-checklist.md).
