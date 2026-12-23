# clasp-service

CLASP Bridge Service: a JSON-RPC style service for managing protocol bridges.

## Overview

`clasp-service` is a headless service designed to be spawned by the CLASP Bridge desktop app (Electron, `apps/bridge`). It communicates via stdin/stdout using JSON messages, one per line, allowing the desktop app to create and manage protocol bridges.

## Architecture

```
┌─────────────────────┐     stdin/stdout      ┌──────────────────┐
│   Electron App      │ ◄──────────────────► │  clasp-service   │
│   (Desktop UI)      │      JSON-RPC         │  (Bridge Manager)│
└─────────────────────┘                       └──────────────────┘
                                                      │
                                      ┌───────────────┼───────────────┐
                                      ▼               ▼               ▼
                                 ┌─────────┐    ┌─────────┐    ┌─────────┐
                                 │OSC Bridge│   │MIDI Bridge│  │MQTT Bridge│
                                 └─────────┘    └─────────┘    └─────────┘
```

## Features

- **Bridge Management**: Create, delete, and list protocol bridges
- **Health Monitoring**: Get diagnostics and health status for all bridges
- **Signal Routing**: Send signals through bridges programmatically
- **Event Streaming**: Receive real-time events from bridges

## Supported Protocols

Enabled via Cargo features. All of them are default features; `lens` (WASM transforms) is opt-in, and `full` is every protocol plus `lens`:

| Protocol | Feature Flag | Description |
|----------|--------------|-------------|
| OSC | `osc` | Open Sound Control |
| MIDI | `midi` | Musical Instrument Digital Interface |
| Art-Net | `artnet` | DMX over Ethernet |
| sACN | `sacn` | Streaming ACN (E1.31) |
| DMX | `dmx` | Direct DMX output |
| MQTT | `mqtt` | Message Queue Telemetry Transport |
| WebSocket | `websocket` | WebSocket client/server |
| Socket.IO | `socketio` | Socket.IO client |
| HTTP | `http` | HTTP REST server or client |

## Building

```bash
# Build with all features
cargo build -p clasp-service --release --all-features

# Build with only some protocols
cargo build -p clasp-service --release --no-default-features --features "osc,midi,mqtt"
```

## Usage

The service is typically launched by the Electron app, but can be run manually for testing:

```bash
./clasp-service
```

It first writes a `ready` message listing the protocols it was built with. Then send JSON commands via stdin, one per line:

```json
{"type": "create_bridge", "source": "osc", "source_addr": "0.0.0.0:8000", "target": "clasp", "target_addr": "internal"}
```

## JSON-RPC Commands

### create_bridge
Create a new protocol bridge.

```json
{
  "type": "create_bridge",
  "id": "optional-custom-id",
  "source": "osc",
  "source_addr": "0.0.0.0:8000",
  "target": "osc",
  "target_addr": "127.0.0.1:9000",
  "config": {}
}
```

`source` is the protocol and `source_addr` its address: a bind address, a URL, a broker, a MIDI port or a serial port, depending on the protocol. `target` is `clasp` for a bridge whose signals go to the app (as `signal` events); for OSC, MIDI and Art-Net, naming the bridge's own protocol makes `target_addr` its output. `config` holds the protocol's options.

### delete_bridge
Remove an existing bridge.

```json
{
  "type": "delete_bridge",
  "id": "bridge-id"
}
```

### list_bridges
List all active bridges.

```json
{"type": "list_bridges"}
```

### get_diagnostics
Get detailed diagnostics for a specific bridge or all bridges.

```json
{"type": "get_diagnostics", "bridge_id": "optional-id"}
```

### health_check
Get overall service health status.

```json
{"type": "health_check"}
```

### send_signal
Send a signal through a specific bridge.

```json
{
  "type": "send_signal",
  "bridge_id": "bridge-id",
  "address": "/control/fader1",
  "value": 0.75,
  "request_id": "optional, given back in the reply"
}
```

The address is a full CLASP address under the bridge's namespace (`/osc/fader1`
for an OSC bridge). The reply is an `error` when the bridge could not send, for
example an OSC bridge with no output address.

### ping
Health ping.

```json
{"type": "ping"}
```

### shutdown
Gracefully shutdown the service.

```json
{"type": "shutdown"}
```

## Response Format

All responses follow this format:

```json
{"type": "ok", "data": {...}}
```

Or for errors:

```json
{"type": "error", "message": "Error description"}
```

A reply to a `send_signal` with a `request_id` carries it back; an error about one bridge carries its `bridge_id`.

## Events

The service emits events for bridge activity:

### ready
Sent once at startup.

```json
{"type": "ready", "protocols": ["osc", "midi", "mqtt"]}
```

### signal
Received signal from a bridge. A bundle gives one `signal` per message. For a
published signal (a MIDI note) `signal_type` is `event` or `stream`; a SET has
none.

```json
{
  "type": "signal",
  "bridge_id": "bridge-id",
  "address": "/osc/fader1",
  "value": 0.5
}
```

### bridge_event
Bridge status changes.

```json
{
  "type": "bridge_event",
  "bridge_id": "bridge-id",
  "event": "connected|disconnected|error",
  "data": "optional details"
}
```

## Testing

Run the integration tests:

```bash
cargo test -p clasp-service
```

## License

MIT or Apache-2.0
