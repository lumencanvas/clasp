---
title: Federation
description: Multi-site state sync via hub-leaf topology
order: 4
---

# Federation

Federation connects CLASP routers so that writes made on a hub router reach the sites that own their addresses. Each site runs its own relay with full local functionality, as a leaf of the hub. Clients connect to their local relay and see the values the hub sends it.

## Architecture

Federation uses a hub-leaf topology. Each leaf router owns a namespace (a set of address patterns) and declares it to the hub, which subscribes the leaf to it. From then on every SET and PUBLISH under that namespace that the hub carries, whichever of its clients sent it, reaches the leaf, which applies it and delivers it to its local subscribers.

```
Site A (Leaf)            Hub Router            Site B (Leaf)
owns /site-a/**   <---   clients write  --->   owns /site-b/**
local clients            to both               local clients
```

Writes go one way, from the hub to the leaves. A leaf does not send its own clients' writes to the hub, so they stay on that leaf and never reach another leaf. The hub subscribes each leaf only to the namespaces it declares. To reach a site from anywhere, write to its namespace on the hub. The `clasp-federation` crate has `FederationLink::forward_set` and `forward_publish` for a program that forwards its own writes to a peer; the relay does not call them.

## Setup

Federation requires the `federation` feature flag at build time. All three relays can run on separate machines, in separate containers, or on the same host with different ports.

### 1. Start the Hub

The hub accepts connections from leaves. It does not need its own namespace. Started without `--auth-port` it runs in open mode, where any client may act as a federation peer, so use open mode only on a trusted network and see [Authentication](#authentication) for the rest:

```bash
clasp-relay
```

### 2. Start Leaf A

Connect to the hub and declare namespace ownership:

```bash
clasp-relay \
  --federation-hub ws://hub:7330 \
  --federation-id site-a \
  --federation-namespace "/site-a/**"
```

### 3. Start Leaf B

```bash
clasp-relay \
  --federation-hub ws://hub:7330 \
  --federation-id site-b \
  --federation-namespace "/site-b/**"
```

### 4. Verify

Subscribe on Site A, then set a value under its namespace on the hub:

```bash
# On a client connected to Site A
clasp sub -s ws://site-a:7330 '/site-a/**'

# On a client connected to the hub
clasp pub -s ws://hub:7330 /site-a/greeting '"hello from the hub"'

# The subscriber on Site A prints:
# /site-a/greeting "hello from the hub"
```

## Namespace Ownership

Each leaf declares which address patterns it owns using `--federation-namespace`. The flag is repeatable for multiple namespaces:

```bash
clasp-relay \
  --federation-hub ws://hub:7330 \
  --federation-id lighting-site \
  --federation-namespace "/lights/**" \
  --federation-namespace "/fixtures/**" \
  --federation-namespace "/scenes/**"
```

Namespace rules:

- Wildcards `*` (single segment) and `**` (multi-segment) are supported.
- Keep namespaces apart between leaves. If two leaves declare the same path, both receive its writes.
- The hub does not own any namespace. It sends each leaf the writes under that leaf's namespaces.
- A leaf applies writes from its own clients locally and does not forward them to the hub.
- Without `--federation-namespace` a leaf declares `/**`. Without `--federation-id` it names itself `relay-` followed by 16 random characters.

## Sync Protocol

When a leaf connects (or reconnects) to the hub:

1. **HELLO**: the leaf connects as a client with the HELLO feature `federation` and, on an authenticated hub, its `--federation-token`.
2. **WELCOME and snapshot**: the hub answers as it does every client, with WELCOME and then a snapshot of the params the session may read: every param on an open hub, those its token's read scopes cover on an authenticated one. The leaf applies each of them.
3. **DeclareNamespaces**: the leaf tells the hub which namespaces it owns. The hub checks the token's scopes, subscribes the leaf to each namespace and answers with an ACK.

From then on every write the hub carries under those namespaces reaches the leaf. A leaf applies the hub's writes in the order they arrive. The revisions they carry are the hub's and are not checked against the leaf's own copy.

A hub also answers **RequestSync** (a snapshot of the requested patterns, which must fall inside the declared namespaces, then **SyncComplete**) and **RevisionVector** (the params under the declared namespaces that the hub holds at a newer revision than the vector lists). The relay's leaf does not send either.

## Loop Prevention

Writes travel only from the hub to a leaf, and a leaf sends nothing back, so a write cannot loop between them. FederationSync messages carry an `origin` field naming the router that sent them.

## Authentication

On a hub started with `--auth-port`, every leaf presents a token in its HELLO, and the HELLO feature `federation` alone does not make it a peer. The token needs:

- a `federation:` scope (or `admin:`) covering every namespace the leaf declares,
- a `read` scope covering those namespaces, which is what the hub sends the leaf.

The leaf writes nothing to the hub, so it needs no `write` scope.

A `federation:` scope grants no reading or writing by itself. A token without one connects as an ordinary client, and its federation messages are refused with error 403.

A capability token from the hub's trust anchor fits this well (the hub needs the `caps` feature):

```bash
clasp token cap create --key root.key --subject site-a \
  --scopes "federation:/site-a/**,read:/site-a/**" \
  --expires 90d
# Output: cap_<token>

# Hub
clasp-relay --auth-port 7350 --trust-anchor root.pub --no-guest --no-register

# Leaf: --federation-token takes the token itself, not a file
clasp-relay \
  --federation-hub ws://hub:7330 \
  --federation-id site-a \
  --federation-namespace "/site-a/**" \
  --federation-token cap_<token>
```

For TLS-encrypted federation links, use `wss://` instead of `ws://`:

```bash
clasp-relay \
  --federation-hub wss://hub.example.com:7330 \
  --federation-id site-a \
  --federation-namespace "/site-a/**" \
  --federation-token cap_<token>
```

## Reconnection

Leaves automatically reconnect to the hub if the connection drops, every 5 seconds, with no limit on attempts. On reconnect the steps above run again: the snapshot after WELCOME brings the leaf the current values the token may read, but events published while it was away are not sent again.

## Docker Compose Example

A multi-site federation deployment:

```yaml
services:
  hub:
    image: ghcr.io/lumencanvas/clasp-relay:5.0.0
    ports:
      - "7330:7330"
      - "7350:7350"
    command: --auth-port 7350 --trust-anchor /etc/clasp/root.pub --no-guest --no-register
    volumes:
      - ./root.pub:/etc/clasp/root.pub:ro

  leaf-a:
    image: ghcr.io/lumencanvas/clasp-relay:5.0.0
    ports:
      - "7331:7330"
    command: >
      --federation-hub ws://hub:7330
      --federation-id site-a
      --federation-namespace "/site-a/**"
      --federation-token ${SITE_A_TOKEN}
    depends_on:
      - hub

  leaf-b:
    image: ghcr.io/lumencanvas/clasp-relay:5.0.0
    ports:
      - "7332:7330"
    command: >
      --federation-hub ws://hub:7330
      --federation-id site-b
      --federation-namespace "/site-b/**"
      --federation-token ${SITE_B_TOKEN}
    depends_on:
      - hub
```

`SITE_A_TOKEN` and `SITE_B_TOKEN` are capability tokens made as in [Authentication](#authentication), each scoped to its own site. Start the federation:

```bash
SITE_A_TOKEN=cap_... SITE_B_TOKEN=cap_... docker compose up -d
```

The image's entrypoint is `clasp-relay`, so `command` holds only its options. The image also holds the chat app's `/etc/clasp/chat.json`, which a relay started without `--app-config` uses, with a deprecation warning, as 4.5 did; pass `--app-config` with your own file to choose the rules. Each leaf exposes its own WebSocket port (7331, 7332) for local client connections. The hub runs on 7330: clients that write to the sites connect there.

## Next Steps

- [Discovery](./discovery.md): automatic router and device discovery
- [App Config](./app-config.md): declarative scopes and write rules
- [Architecture](../concepts/architecture.md): how routers, clients and bridges fit together
