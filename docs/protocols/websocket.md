---
title: WebSocket Bridge
description: Generic WebSocket JSON bridge for CLASP
order: 9
---

# WebSocket Bridge

Bridge plain WebSocket connections to CLASP with small JSON messages. It suits web pages, scripts and devices that can open a WebSocket but do not use the CLASP binary protocol or an SDK.

The bridge runs as a WebSocket server that clients connect to, or as a client of another WebSocket server.

## Quick Start

Start a CLASP router, then the bridge:

```bash
clasp bridge -b websocket -a 127.0.0.1:9000 -r ws://localhost:7330
```

`clasp bridge` listens on `127.0.0.1` (this machine only) unless told otherwise, because its clients write to the router with the bridge's token. To accept other machines, pass `-a 0.0.0.0:9000`, after scoping the token (see below).

Connect from any WebSocket client:

```javascript
const ws = new WebSocket('ws://localhost:9000');

ws.onopen = () => {
  ws.send(JSON.stringify({ address: '/lights/brightness', value: 0.8 }));
};

ws.onmessage = (event) => {
  const msg = JSON.parse(event.data);
  console.log(msg.address, msg.value);
};
```

You can also add a WebSocket connection in the Bridge app.

## Messages

### From a WebSocket client to CLASP

| Frame | Becomes |
|---|---|
| JSON with `address` and `value` | A SET of `value` at `address` |
| JSON with `address` and `data` | A SET of `data` at `address` |
| JSON with `address` but neither `value` nor `data` | A SET of the whole object at `address` |
| JSON without `address` | A SET at `/ws/message` of its `value` or `data`, or of the whole object without them |
| Text that is not JSON | A SET of the text at `/ws/text` |
| Binary | A SET of the bytes at `/ws/binary` |

The `address` is used as given, so a client can write any address the bridge's router token allows. Give the bridge a token scoped to the addresses its clients should reach.

### From CLASP to WebSocket clients

A SET under `/ws/` on the router is sent to every connected client as:

```json
{ "address": "/ws/status", "value": "ready" }
```

There are no subscribe, get or snapshot messages: clients receive every SET under `/ws/`. A value the bridge just received from a client is not sent back out.

## Configuration

With `clasp bridge -b websocket`:

| Flag or option | Default | Description |
|---|---|---|
| `-a`, `--addr` | `127.0.0.1:8080` | Bind address in server mode (pass `0.0.0.0:PORT` to accept other machines); the URL to connect to in client mode |
| `-o mode=` | `server` | `server` or `client` |
| `-o namespace=` | `/ws` | Address prefix, for example `-o namespace=/web` |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

The namespace decides which SETs go out to clients, and where messages without an address are put. The bridge pings every 30 seconds. In client mode it reconnects 5 seconds after a disconnect. The Bridge app's WebSocket connection listens on the address in its form, `0.0.0.0:8080` if none is given.

The bridge does not authenticate its clients, and a browser page from any site may open a WebSocket to it (browsers do not apply CORS to WebSockets). Anyone who can reach its port can write any address the bridge's router token allows.

From Rust, `WebSocketBridgeConfig` in the `clasp-bridge` crate (`websocket` feature) also sets the message format (`Json`, `MsgPack` or `Raw`), and headers for client mode.

## Use Cases

**Simple web integrations**: connect a web page to CLASP with plain JavaScript and no build step.

**Prototyping**: test from a browser console or a tool such as websocat.

**Services without a CLASP SDK**: any language with a WebSocket library can write values.

**Constrained devices**: microcontrollers that support WebSocket but not the CLASP binary protocol.

## Differences from the CLASP WebSocket Transport

The CLASP router itself uses WebSocket as a transport for the binary CLASP protocol. This bridge is different:

| | CLASP WebSocket Transport | WebSocket JSON Bridge |
|---|---|---|
| Protocol | CLASP binary frames | JSON text messages |
| Port | Router port (7330) | Bridge port |
| SDK required | Yes | No |
| What a client can do | Everything | Write values; receive SETs under `/ws/` |
| Performance | Higher (binary) | Lower (JSON parsing) |

Use the CLASP WebSocket transport (via an SDK) for production applications. Use the bridge for quick integrations and clients that cannot use an SDK.

## Troubleshooting

**Cannot connect**
- Check the bridge printed `Connected` for the router and is listening on the address you connect to.
- `clasp bridge` listens on `127.0.0.1` by default, which accepts this machine only. In server mode, pass `-a 0.0.0.0:PORT` to accept connections from other machines.

**Clients receive nothing**
- Only SETs under `/ws/` reach clients. Write to `/ws/...` from CLASP.

**Writes do not reach the router**
- Check the bridge's router token may write the addresses used. Run `clasp sub '/**' -s ws://localhost:7330` to see what arrives.

## Next Steps

- [HTTP Bridge](http.md): REST API for one-shot requests
- [Protocol Bridges Overview](../protocols/README.md): all protocol bridges
- [JavaScript SDK](../sdk/javascript.md): for production web applications, use the SDK instead
