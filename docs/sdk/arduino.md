---
title: Arduino SDK
description: Use CLASP on Arduino, ESP32, and ESP8266
order: 5
---

# Arduino SDK

The CLASP Arduino library connects microcontrollers to a CLASP router over TCP. It works with any board that provides an Arduino `Client` interface: ESP32, ESP8266, Ethernet shields, and more.

> **The library speaks raw TCP, not WebSocket.** `clasp-relay` has no TCP listener, so a board cannot connect to it. The server that accepts it is `clasp-router` built with the `tcp` feature (see [Running a router](#running-a-router)), or your own program that embeds the [`clasp-router` crate](rust.md#which-crate-do-i-need) with its `tcp` feature.

## Installation

Download or clone `bindings/arduino/Clasp/` into your Arduino libraries folder:

```
~/Arduino/libraries/Clasp/
```

## Running a router

`clasp-router` is in the CLASP repository. The `tcp` feature is not on by default:

```bash
git clone https://github.com/lumencanvas/clasp.git
cd clasp
cargo run --release -p clasp-router-server --features tcp -- --transport tcp --listen 0.0.0.0:7330
```

Add `--announce` to let boards find it with mDNS (see [ClaspDiscovery](#claspdiscovery-optional)). One `clasp-router` process serves one transport, so browsers cannot join the same process over WebSocket. The library sends no token: leave the router in its default open mode, on a network you trust.

```
┌──────────┐       TCP        ┌──────────────┐
│  ESP32   │ ───────────────> │ CLASP Router │
│  (WiFi)  │   port 7330     │  (--transport │
└──────────┘                  │    tcp)       │
                              └──────────────┘
```

No special wiring is needed beyond your board's network connection (WiFi or Ethernet).

## Quick Start

```cpp
#include <WiFi.h>  // ESP8266: <ESP8266WiFi.h>
#include <Clasp.h>

const int LED_PIN = 2;

WiFiClient tcp;
ClaspClient clasp(tcp);

bool connectClasp() {
  if (!clasp.connect("192.168.1.100", 7330, "ESP32 Sensor")) return false;
  clasp.set("/sensors/esp32/status", "online");
  return true;
}

void onMessage(const char* address, ClaspValue value) {
  if (value.type == ClaspValue::Float) {
    analogWrite(LED_PIN, value.f * 255);
  }
}

void setup() {
  Serial.begin(115200);
  WiFi.begin("MyNetwork", "password");
  while (WiFi.status() != WL_CONNECTED) delay(500);

  while (!connectClasp()) delay(2000);
  clasp.subscribe("/lights/brightness", onMessage);
}

void loop() {
  if (!clasp.loop()) {
    delay(2000);
    connectClasp();  // keeps the subscription
    return;
  }

  static unsigned long last = 0;
  if (millis() - last > 1000) {
    last = millis();
    float temp = analogRead(A0) * 0.1;
    clasp.set("/sensors/esp32/temperature", temp);
  }
}
```

## API Reference

### ClaspClient

```cpp
ClaspClient(Client& client);
```

Accepts any Arduino `Client`: `WiFiClient`, `EthernetClient`, `WiFiClientSecure`, etc.

#### Connection

| Method | Description |
|--------|-------------|
| `bool connect(host, port, name)` | Connect to a CLASP router and wait up to 5 s for its WELCOME. Port defaults to 7330. Sends existing subscriptions again. |
| `bool connected()` | Returns true if connected. |
| `void disconnect()` | Close the connection. |

#### Publishing

| Method | Description |
|--------|-------------|
| `bool set(address, value)` | Set a persistent param. Overloads for `float`, `int32_t`, `const char*`, `bool`. |
| `bool emit(address)` | Fire a valueless event. |
| `bool emit(address, value)` | Fire an event with a float payload. |
| `bool stream(address, value)` | Send high-rate data (float). |

#### Subscribing

```cpp
typedef void (*MessageCallback)(const char* address, ClaspValue value);

bool subscribe(const char* pattern, MessageCallback callback);
bool unsubscribe(const char* pattern);
```

Supports `*` (single-level) and `**` (multi-level) wildcards. Max subscriptions: `CLASP_MAX_SUBSCRIPTIONS` (default 4). A pattern can be up to 63 characters. `subscribe()` returns `false` when it is not connected, when every slot is taken, or when the pattern is too long.

There is no `get`. The router answers a subscription with the current values of the matching params, so subscribe to an address to read it.

Subscriptions survive a lost connection: the next `connect()` sends them again. Subscribing the same pattern and callback again does nothing and returns `true`, so a sketch may also call `subscribe()` after every `connect()`. `unsubscribe()` while disconnected returns `false`, but the subscription is not sent again.

#### Loop

```cpp
bool loop();
```

Must be called in `loop()`. Reads available TCP bytes, reassembles frames, and dispatches callbacks. Returns `false` if disconnected.

### ClaspValue

```cpp
struct ClaspValue {
  enum Type : uint8_t { Null, Bool, Int, Float, String, Bytes };
  Type type;
  union { bool b; int32_t i; float f; };
  const char* str;  // Points into receive buffer (zero-copy)
  uint16_t len;     // String/bytes length
};
```

String values point into the receive buffer and are valid until the next `loop()` call. Copy them if you need to keep them.

### ClaspDiscovery (optional)

```cpp
#include <ClaspDiscovery.h>

ClaspDiscovery discovery;
ClaspDiscoveryResult result;

if (discovery.find(result, 5000)) {
  Serial.print("Found router: ");
  Serial.println(result.host);
  clasp.connect(result.host, result.port);
}
```

Sends an mDNS query for `_clasp._tcp.local` and returns the first result. Needs a board whose core has `WiFiUdp.h` (ESP32, ESP8266, Pico W); elsewhere the class does not exist. `clasp-router --announce` can be found this way, and so can `clasp-relay --announce` on a relay built with the `announce` feature.

## Configuration

Define these before `#include <Clasp.h>` to override defaults, the same way in every file that includes it:

| Define | Default | Description |
|--------|---------|-------------|
| `CLASP_MAX_PACKET_SIZE` | 256 | Size of the send and of the receive buffer, in bytes. At least 96 |
| `CLASP_MAX_SUBSCRIPTIONS` | 4 | Max concurrent subscriptions |
| `CLASP_KEEPALIVE_MS` | 15000 | Keepalive interval (0 to disable) |

```cpp
#define CLASP_MAX_PACKET_SIZE 512
#define CLASP_MAX_SUBSCRIPTIONS 8
#include <Clasp.h>
```

Or set them as build flags, for example `build_flags = -DCLASP_MAX_PACKET_SIZE=512` in `platformio.ini`, or name the sizes in the sketch:

```cpp
ClaspClientSized<512, 8> clasp(tcp);          // packet size, subscriptions
ClaspClientSized<512, 8, 30000> other(tcp2);  // and keepalive in ms
```

The buffers belong to the object the sketch declares, so the sizes need not match how the library was built. Up to library version 1.1.0 a define in the sketch changed the class layout in the sketch only and corrupted memory.

A 4-byte length prefix counts toward the packet size. Larger messages are dropped, including the snapshot that answers a subscription: the router packs many params into one frame, so a wide pattern such as `/**` needs a larger buffer or a narrower pattern. A router with a name over 35 characters may need more than 96 bytes for its WELCOME.

## Memory Usage

The library does not allocate on the heap. Everything is in the `ClaspClient` object. Measured with `avr-gcc` (Arduino Uno):

| Configuration | `sizeof(ClaspClient)` |
|-----------|-----|
| Defaults (256 byte packets, 4 subscriptions) | 828 bytes |
| 128 byte packets, 2 subscriptions | 430 bytes |

That is two buffers of `CLASP_MAX_PACKET_SIZE`, 71 bytes for each subscription and 32 bytes for the rest; a little more on 32-bit boards. A sketch that connects, subscribes and sets takes about 4 KB of flash on an Uno, without the network library. `ClaspDiscovery::find` uses about 512 bytes of stack while it runs.

## Examples

| Example | Description |
|---------|-------------|
| `BasicPublisher` | Publish sensor readings every second |
| `BasicSubscriber` | Subscribe to addresses and control outputs |
| `WiFiExample` | Full WiFi setup with reconnection |
| `EthernetExample` | Ethernet shield usage |
| `DiscoveryExample` | Find routers with mDNS |

## Limitations

- **TCP only**: no WebSocket or QUIC, so no connection to `clasp-relay`
- **No E2E encryption**: constrained devices lack the crypto primitives; keep it on a trusted LAN. `clasp-router --transport tcp` does not serve TLS; `WiFiClientSecure` needs a TLS proxy in front of it
- **No auth tokens**: HELLO is sent without a token, so a router in authenticated mode refuses the board
- **Fixed buffers**: messages larger than `CLASP_MAX_PACKET_SIZE` are dropped
- **No arrays or maps**: one in a SET arrives as `Null`; one in a snapshot ends it, and the params after it are missed. 64-bit integers are cut to 32 bits and doubles to floats
- **Single connection**: one router connection per `ClaspClient` instance

## Platform Compatibility

The library works with any board that provides an Arduino `Client` interface (the standard abstract class for TCP connections). This includes:

| Board | Network | Notes |
|-------|---------|-------|
| ESP32 | WiFi, Ethernet | Most common target. `WiFiClient` or `EthernetClient`. |
| ESP8266 | WiFi | `WiFiClient` from `<ESP8266WiFi.h>`. Limited RAM: consider reducing `CLASP_MAX_PACKET_SIZE`. |
| Arduino Uno + Ethernet Shield | Ethernet | 2 KB RAM: set `CLASP_MAX_PACKET_SIZE` to 128 and `CLASP_MAX_SUBSCRIPTIONS` to 2. |
| Arduino Mega + Ethernet Shield | Ethernet | 8 KB RAM: default settings work. |
| Teensy 4.x | Ethernet (built-in on 4.1) | Fast, plenty of RAM. |
| RP2040 (Pico W) | WiFi | Via the Arduino-Pico core's `WiFiClient`. |
| STM32 + W5500 | Ethernet | Via the STM32Ethernet library. |

The examples are compiled for the ESP32, ESP8266, Pico W and Mega, and the client is tested on a desktop against a real router. It has not been run on every board in this table.

Any board not listed above should work as long as it has a `Client`-compatible TCP library and enough RAM for the buffers (about 830 bytes with defaults).

## Next Steps

- [JavaScript SDK](javascript.md): build CLASP clients in JS/TS
- [Easy Client SDK](easy-client.md): high-level SDK for JS/TS
- [Core Concepts](../concepts/architecture.md): CLASP architecture and signal types
