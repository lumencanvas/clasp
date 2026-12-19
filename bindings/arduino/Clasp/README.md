# CLASP Arduino Library

Connect Arduino, ESP32, and ESP8266 to a CLASP router over TCP.

**This library speaks raw TCP, not WebSocket.** `clasp-relay` has no TCP listener, so a board cannot connect to it. Run `clasp-router`, built with its `tcp` feature, from the CLASP repository:

```bash
cargo run --release -p clasp-router-server --features tcp -- --transport tcp --listen 0.0.0.0:7330
```

It serves one transport at a time, and the library sends no token, so leave the router in its default open mode and keep it on a trusted network.

## Features

- Set params, emit events, send streams
- Subscriptions with wildcards (`*`, `**`), kept across reconnects. A subscription first gets the current values, so subscribe to read state: there is no `get`
- Zero heap allocation -- fixed buffers only
- Works with any Arduino `Client` (WiFi, Ethernet, etc.)
- Optional mDNS discovery

## Quick Start

```cpp
#include <WiFi.h>
#include <Clasp.h>

WiFiClient tcp;
ClaspClient clasp(tcp);

void onMessage(const char* address, ClaspValue value) {
  Serial.print(address);
  Serial.print(" = ");
  if (value.type == ClaspValue::Float) Serial.println(value.f);
}

void setup() {
  Serial.begin(115200);
  WiFi.begin("SSID", "password");
  while (WiFi.status() != WL_CONNECTED) delay(500);

  if (clasp.connect("192.168.1.100", 7330, "Arduino")) {
    clasp.subscribe("/sensors/**", onMessage);
    clasp.set("/devices/arduino/status", "online");
  }
}

void loop() {
  clasp.loop();
}
```

## Installation

Copy this folder to `~/Arduino/libraries/Clasp/`.

## Examples

| Example | Description |
|---------|-------------|
| BasicPublisher | Publish sensor readings |
| BasicSubscriber | Subscribe and control outputs |
| WiFiExample | Full WiFi with reconnection |
| EthernetExample | Ethernet shield usage |
| DiscoveryExample | mDNS router discovery |

mDNS discovery finds routers that announce `_clasp._tcp`, such as `clasp-router --transport tcp --announce` (a `clasp-router` built with the `tcp` feature). On a board without `WiFiUdp.h` (an Uno or Mega with an Ethernet shield) there is no `ClaspDiscovery`; give the board the router's address.

## Reconnecting

When `loop()` returns false, call `connect()` again. It sends the subscriptions you already made to the router again. Calling `subscribe()` with the same pattern and callback after each `connect()` is fine too: it does nothing the second time.

## Configuration

Define before `#include <Clasp.h>` in every file that includes it, or set them as build flags (`build_flags = -DCLASP_MAX_PACKET_SIZE=512` in PlatformIO):

```cpp
#define CLASP_MAX_PACKET_SIZE 512    // Default: 256
#define CLASP_MAX_SUBSCRIPTIONS 8    // Default: 4
#define CLASP_KEEPALIVE_MS 30000     // Default: 15000
#include <Clasp.h>
```

Or name the sizes in the sketch: `ClaspClientSized<512, 8> clasp(tcp);`. The buffers are part of the object your sketch declares, so the sizes need not match how the library was built. Up to library version 1.1.0 a define in the sketch corrupted memory.

## Running Tests

Desktop tests (no Arduino hardware needed):

```bash
cd test
make test
```

## Documentation

Full docs at [docs.clasp.to](https://docs.clasp.to/sdk/arduino).

## License

MIT / Apache-2.0
