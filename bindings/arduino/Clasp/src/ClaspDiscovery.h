#ifndef CLASP_DISCOVERY_H
#define CLASP_DISCOVERY_H

#include <stdint.h>

struct ClaspDiscoveryResult {
  char host[64];
  uint16_t port;
  char name[32];
};

// Discovery needs WiFiUDP. Boards without it (an Uno with an Ethernet shield)
// compile the rest of the library, without ClaspDiscovery.
#if defined(ESP32) || defined(ESP8266) || defined(ARDUINO_ARCH_RP2040)
#define CLASP_HAS_DISCOVERY 1
#elif defined(ARDUINO) && defined(__has_include)
#if __has_include(<WiFiUdp.h>)
#define CLASP_HAS_DISCOVERY 1
#endif
#endif

#ifdef CLASP_HAS_DISCOVERY
#include <Arduino.h>
#include <WiFiUdp.h>

class ClaspDiscovery {
public:
  ClaspDiscovery();

  // Send an mDNS query for _clasp._tcp.local and wait for a response.
  // Returns true if a router was found within timeoutMs.
  bool find(ClaspDiscoveryResult& result, unsigned long timeoutMs = 5000);

private:
  WiFiUDP _udp;
  bool sendQuery();
  bool parseResponse(const uint8_t* buf, size_t len, ClaspDiscoveryResult& result);
};

#endif // CLASP_HAS_DISCOVERY

#endif // CLASP_DISCOVERY_H
