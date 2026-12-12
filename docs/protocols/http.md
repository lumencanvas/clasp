---
title: HTTP Bridge
description: REST API bridge for CLASP
order: 8
---

# HTTP Bridge

Bridge HTTP requests to CLASP. The HTTP bridge serves a small REST API for setting values, sending events and reading values under its namespace from any HTTP client: curl, browser fetch, webhooks or backend services. No CLASP SDK required.

## Quick Start

Start a CLASP router, then the bridge:

```bash
clasp bridge -b http -r ws://localhost:7330
```

The bridge serves HTTP on `127.0.0.1:3000`, this machine only, and connects to the router. To serve other machines, pass `-a 0.0.0.0:3000` (see [Security](#security) first). Paths under `/api` map to CLASP addresses under `/http`:

```bash
# Set /http/lights/brightness
curl -X PUT http://localhost:3000/api/lights/brightness \
  -H "Content-Type: application/json" \
  -d '{"value": 0.8}'

# Read it back
curl http://localhost:3000/api/lights/brightness

# Emit an event at /http/cue/go
curl -X POST http://localhost:3000/api/cue/go \
  -H "Content-Type: application/json" \
  -d '{"value": {"scene": "intro"}}'

# Every value the bridge holds
curl http://localhost:3000/api/signals
```

You can also add an HTTP connection in the Bridge app.

## Endpoints

| Method | Path | Does |
|---|---|---|
| `PUT` | `/api/{path}` | SET `/http/{path}` to the body's `value` (or to the whole body if it has no `value`) |
| `POST` | `/api/{path}` | Emit an event at `/http/{path}` with the body's `value` (or the whole body) |
| `DELETE` | `/api/{path}` | SET `/http/{path}` to null, if the bridge holds a value there |
| `GET` | `/api/{path}` | The value at `/http/{path}`; if there is none, the value at `/{path}`; else 404 |
| `GET` | `/api/signals` | Every value the bridge holds, as `{signals: [{address, value}], count}` |
| `GET` | `/api/health` | `{status: "ok"}` |

Responses are JSON. A PUT answers `{address, value, status: "set"}`, a POST `{address, value, status: "published"}`.

## What GET returns

The bridge answers GET from the values it holds: those PUT through it, and the values set under `/http/` on the router, which it receives because it subscribes to its namespace. Values outside `/http/` are not readable through the bridge; use an SDK, or set them under `/http/` with a rule.

`GET /api/{path}` reads `/http/{path}` first. When nothing is there it reads `/{path}`, which is the address earlier versions read, so `GET /api/http/foo` still returns `/http/foo`. The response's `address` says which it found.

## Values

JSON maps to CLASP values directly:

| JSON | CLASP |
|---|---|
| number | Int or Float |
| string | String |
| boolean | Bool |
| array | Array |
| object | Map |
| null | Null |

## Configuration

With `clasp bridge -b http`:

| Flag or option | Default | Description |
|---|---|---|
| `-a`, `--addr` | `127.0.0.1:3000` | Address to serve on. Pass `-a 0.0.0.0:3000` to serve other machines, with a token. |
| `-o base_path=` | `/api` | Path prefix of the endpoints |
| `-o token=` | none | Bearer token every request but `{base}/health` must carry (`Authorization: Bearer <token>`) |
| `-o cors_origins=` | none | Browser origins allowed to call the bridge; `*` for any. None: no CORS headers. |
| `-o cors=` | `true` | `false` sends no CORS headers even for listed origins |
| `-o allow_unauthenticated=` | `false` | Serve a non-loopback address without a token |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

From Rust, `HttpBridgeConfig` in the `clasp-bridge` crate (`http` feature) also sets the namespace and a client mode that sends CLASP values to an HTTP endpoint.

## Security

Anyone who can call the bridge can set values under `/http/`, with the bridge's router token, so:

- It listens on `127.0.0.1` unless told otherwise (`clasp bridge`, `clasp http` and the Bridge app alike).
- With a token (`-o token=`, the Bridge app's Auth Token field), every request but `{base}/health` needs `Authorization: Bearer <token>`; others get 401.
- It refuses to start on an address other machines can reach without a token, unless `-o allow_unauthenticated=true`.
- It sends CORS headers only for the origins in `cors_origins` (`*` for any). With none, a web page from another origin cannot call it, even when it listens on `127.0.0.1`.

Give the bridge a router token scoped to `/http/**`. Until 5.0 the bridge took no token, answered CORS for any origin, and the Bridge app served `0.0.0.0:3000` whatever its form said.

## Use Cases

**Webhooks**: receive HTTP webhooks from third-party services and turn them into CLASP events.

**REST integrations**: connect backend services written in any language to CLASP without installing an SDK.

**One-shot queries**: inspect or set values from the command line with curl.

**Dashboards**: poll values for dashboards that cannot subscribe.

## Troubleshooting

**CORS errors in the browser**
- Add the page's origin to `cors_origins` (or serve the page from the bridge's origin). With a token, the page must send `Authorization: Bearer <token>`.

**404 on GET**
- The bridge holds no value at that address yet. Check `/api/signals`, and remember paths map under `/http/`.

**The bridge exits with a connection error**
- Check the `-r` URL and that the relay is running.

## Next Steps

- [WebSocket Bridge](websocket.md): persistent connections with JSON messages
- [Protocol Bridges Overview](../protocols/README.md)
