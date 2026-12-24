---
title: MQTT Bridge
description: Bridge MQTT to CLASP
order: 4
---

# MQTT Bridge

Bridge MQTT messages to CLASP. MQTT topics map to CLASP paths under the `/mqtt` namespace. The bridge supports both standalone mode (connecting to an external MQTT broker) and embedded server mode (the relay acts as the MQTT broker).

## Quick Start

**Standalone bridge**: connects to an existing MQTT broker and forwards messages to a CLASP router:

```bash
clasp bridge -b mqtt -a localhost:1883 -r ws://localhost:7330
```

**Embedded in relay**: the relay itself becomes an MQTT broker:

```bash
clasp-relay --mqtt-port 1883
```

MQTT clients connect directly to the relay on port 1883. No external broker needed. This needs a relay built with the `mqtt-server` feature: the relay's Docker image has it, a plain `cargo build` of the relay does not and ignores `--mqtt-port`.

With `--mqtt-tls` and `--cert` and `--key` the relay serves MQTT over TLS only (MQTTS, conventionally port 8883). On a relay that requires tokens, MQTT clients send a token as the password, so the relay warns about plaintext MQTT unless given `--allow-plaintext-mqtt`:

```bash
clasp-relay --auth-port 7350 --app-config app.json \
  --mqtt-port 8883 --mqtt-tls --cert cert.pem --key key.pem
```

Devices that cannot hold a token (4.5 let every MQTT client in) can be let in without a password. `--allow-anonymous-mqtt` gives them read and write on the MQTT namespace; `--mqtt-anonymous-scopes` gives them only the scopes you list, and implies the first. A client that gives a password is still checked as a token, and an empty password counts as none:

```bash
clasp-relay --auth-port 7350 --app-config app.json --mqtt-port 1883 \
  --mqtt-anonymous-scopes "read:/mqtt/sensors/**,write:/mqtt/sensors/**"
```

The relay logs the scopes it lets anonymous clients in with at startup.

## Address Mapping

MQTT topic separators (`/`) map directly to CLASP path separators. The namespace prefix (default `/mqtt`) is prepended:

| MQTT Topic | CLASP Address |
|---|---|
| `sensors/temp` | `/mqtt/sensors/temp` |
| `home/living-room/light` | `/mqtt/home/living-room/light` |
| `device/status` | `/mqtt/device/status` |

The mapping is bidirectional:

- **Inbound**: MQTT publishes are translated to CLASP signals and forwarded to the router.
- **Outbound**: CLASP signals published to addresses under `/mqtt/**` are translated back to MQTT publishes on the corresponding topic.

MQTT wildcard subscriptions (`+` and `#`) are translated to CLASP glob patterns (`*` and `**`):

| MQTT Subscription | CLASP Subscription |
|---|---|
| `sensors/+/temp` | `/mqtt/sensors/*/temp` |
| `sensors/#` | `/mqtt/sensors/**` and `/mqtt/sensors` |

As in MQTT, `sensors/#` also matches `sensors` itself. A CLASP `**` at the end of a pattern needs at least one more segment, so the relay's embedded broker gives `sensors/#` a second subscription, to `/mqtt/sensors`, when the client's token may read it.

To use another namespace, give the standalone bridge `-o namespace=/home`, or the relay's embedded broker `--mqtt-namespace /home`.

## Signal Type Mapping

Every MQTT message becomes a SET (a Param): the latest value per topic is kept in CLASP state and given to late joiners, whether or not the message was retained. In the other direction, a value set under `/mqtt/` is published to the matching topic.

The standalone bridge's `qos` option is the QoS of its MQTT subscription and publishes, between the bridge and the broker. It does not change how CLASP delivers the value.

## Embedded Server Mode

The relay can act as a full MQTT broker, eliminating the need for an external broker like Mosquitto:

```bash
clasp-relay --mqtt-port 1883 --mqtt-namespace /mqtt
```

In this mode:

- MQTT clients connect directly to the relay on the specified port
- MQTT messages are translated to CLASP signals in-process (no network hop)
- CLASP WebSocket clients and MQTT clients share the same state
- Retained MQTT messages are backed by the CLASP state store

This is the recommended setup for new deployments. Use standalone mode only when you need to bridge an existing MQTT broker that other non-CLASP services depend on.

## JSON Payloads

MQTT payloads are interpreted based on content:

**JSON payloads** are parsed into CLASP Map values:

```
MQTT: sensors/temp  {"value": 22.5, "unit": "C"}
CLASP: /mqtt/sensors/temp  Map{"value": 22.5, "unit": "C"}
```

**Numeric strings** are parsed as numbers:

```
MQTT: sensors/temp  "22.5"
CLASP: /mqtt/sensors/temp  22.5
```

**Plain strings** remain as strings:

```
MQTT: device/status  "online"
CLASP: /mqtt/device/status  "online"
```

**Binary payloads** are stored as bytes:

```
MQTT: firmware/chunk  <binary>
CLASP: /mqtt/firmware/chunk  bytes(...)
```

## Configuration

With `clasp bridge -b mqtt`:

| Flag or option | Default | Description |
|---|---|---|
| `-a`, `--addr` | `localhost:1883` | Broker as `host`, `host:port` or `mqtt://host:port` (port 1883 if none), or `mqtts://host:port` for TLS (port 8883 if none) |
| `-o topics=` | `["#"]` | Topic filters to subscribe to: a JSON list, or one topic |
| `-o username=`, `-o password=` | none | Broker credentials. A username without a password logs in with the username only. |
| `-o client_id=` | `clasp-bridge-cli-{pid}` | MQTT client ID |
| `-o qos=` | `0` | QoS of the bridge's subscriptions and publishes (0 to 2) |
| `-o keep_alive=` | `60` | Keep-alive in seconds |
| `-o tls_ca=` | none | PEM file with the CA certificates to trust for an `mqtts://` broker, instead of the system's |
| `-r`, `--router` | `ws://localhost:7330` | CLASP router URL |
| `--token` | `$CLASP_TOKEN` | Token for the router |

```bash
clasp bridge -b mqtt -a broker.local:1883 -o 'topics=["sensors/#"]' -o username=bridge -o password="$MQTT_PASSWORD"
```

The Bridge app's MQTT form sets the same options.

A broker given as `mqtts://`, `ssl://` or `tls://` is reached over TLS. The bridge checks the broker's certificate against the system's root certificates, or only against the CA in `tls_ca` for a broker with a private certificate:

```bash
clasp bridge -b mqtt -a mqtts://broker.example.com -o username=bridge -o password="$MQTT_PASSWORD"
clasp bridge -b mqtt -a mqtts://10.0.0.5:8883 -o tls_ca=/etc/mosquitto/ca.pem
```

In Rust, `MqttBridge::new(config).with_tls()` or `.with_tls_ca(pem)` does the same. Client certificates and MQTT over WebSocket are not supported.

## Troubleshooting

**Connection refused to broker**
- Verify the broker URL is correct and the broker is running: `mosquitto_sub -h localhost -p 1883 -t '#'`
- Port 8883 is usually TLS: use `mqtts://host:8883`, not `host:8883`.
- A TLS error naming the certificate means the broker's certificate is not signed by a CA the bridge trusts; pass the CA with `-o tls_ca=`.
- Check that the broker allows connections from the bridge's IP address

**Messages not appearing in CLASP**
- Confirm the bridge's `topics` filters match the topics you expect
- Check the namespace: messages appear under `/mqtt/...` by default, not at the root

**Retained messages not synced**
- In standalone mode, the bridge receives retained messages on initial subscription. If the broker has no retained messages, CLASP state will be empty.
- In embedded mode, retained messages are stored in the CLASP state store. They survive restarts if the relay persists state (`--persist` or `--journal`), and expire with other params after `--param-ttl` (an hour by default) unless they are set again.

**Duplicate messages**
- MQTT QoS 1 guarantees at-least-once delivery, which may produce duplicates. A repeated PUBLISH sets the same value again, so the state stays the same, but CLASP subscribers can receive the value twice.

## Next Steps

- [Art-Net Bridge](artnet.md): bridge DMX over Ethernet
- [Protocol Bridges Overview](../protocols/README.md)
