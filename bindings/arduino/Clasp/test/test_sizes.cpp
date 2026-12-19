/**
 * Sizes defined in the sketch, not in the library build.
 *
 * Clasp.cpp is compiled on its own and never sees a sketch's #define, so this
 * file sets other sizes than the library defaults and uses all of them. The
 * Makefile builds it with AddressSanitizer, once with larger sizes and once
 * (-DSMALL) with smaller ones: a layout that differs between the two
 * translation units shows up as an overflow.
 */

#ifdef SMALL
#define CLASP_MAX_PACKET_SIZE 128
#define CLASP_MAX_SUBSCRIPTIONS 2
#else
#define CLASP_MAX_PACKET_SIZE 512
#define CLASP_MAX_SUBSCRIPTIONS 8
#endif
#define CLASP_KEEPALIVE_MS 1000

#include "../src/Clasp.h"

#include <cstdio>
#include <string>

#include "mock_client.h"

extern void _clasp_advance_millis(unsigned long ms);
extern void _clasp_reset_millis();

static int failed = 0;

#define ASSERT(cond, msg) do { \
  if (!(cond)) { printf("  FAIL: %s (line %d)\n", msg, __LINE__); failed++; } \
} while (0)

static int calls = 0;
static size_t lastLen = 0;

static void onValue(const char*, ClaspValue value) {
  calls++;
  if (value.type == ClaspValue::String) lastLen = value.len;
}

int main() {
  _clasp_reset_millis();
  ByteClient tcp;
  ClaspClient* clasp = new ClaspClient(tcp);  // on the heap, with red zones

  tcp.welcome();
  ASSERT(clasp->connect("host"), "connects");

  const int slots = CLASP_MAX_SUBSCRIPTIONS;
  char pattern[32];
  for (int i = 0; i < slots; i++) {
    snprintf(pattern, sizeof(pattern), "/slot/%d", i);
    ASSERT(clasp->subscribe(pattern, onValue), "every slot is usable");
  }
  ASSERT(!clasp->subscribe("/one/more", onValue), "one more is refused");

  // Prefix 4, header 4, type and flags 2, two length-prefixed strings
  std::string big(CLASP_MAX_PACKET_SIZE - 12 - 2 * 2 - 4 - 4, 'x');
  ASSERT(clasp->set("/slot/0", big.c_str()), "sends a frame near the limit");
  tcp.set("/slot/0", big.c_str());
  clasp->loop();
  ASSERT(calls == 1 && lastLen == big.size(), "receives a frame near the limit");

  std::string over(CLASP_MAX_PACKET_SIZE, 'x');
  ASSERT(!clasp->set("/slot/0", over.c_str()), "refuses a frame over the limit");

  size_t sent = tcp.tx.size();
  _clasp_advance_millis(1000);
  clasp->loop();
  ASSERT(tcp.tx.size() > sent, "uses the sketch's keepalive");

  delete clasp;
  if (failed == 0) printf("sizes from the sketch: ok\n");
  return failed == 0 ? 0 : 1;
}
