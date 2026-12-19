/**
 * What survives a reconnect: subscriptions, once each.
 */

#include <cstdio>
#include <cstring>

#include "mock_client.h"

extern void _clasp_reset_millis();

static int failed = 0;

#define ASSERT(cond, msg) do { \
  if (!(cond)) { printf("  FAIL: %s (line %d)\n", msg, __LINE__); failed++; } \
} while (0)

static int calls = 0;
static int otherCalls = 0;
static float last = 0;

static void onValue(const char*, ClaspValue value) { calls++; last = value.f; }
static void onOther(const char*, ClaspValue) { otherCalls++; }

static bool reconnect(ByteClient& tcp, ClaspClient& clasp) {
  tcp.drop();
  clasp.loop();
  tcp.welcome();
  return clasp.connect("host");
}

// The examples call subscribe() after every connect().
static void subscribing_after_every_connect_does_not_pile_up() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  for (int i = 0; i < 20; i++) {
    ASSERT(reconnect(tcp, clasp), "connects");
    ASSERT(clasp.subscribe("/a/**", onValue), "subscribe keeps working");
    ASSERT(clasp.subscribe("/b", onOther), "subscribe keeps working");
    ASSERT(tcp.subscribes() == 2, "each is sent once per connection");
  }
  calls = 0;
  tcp.set("/a/x", 1.0f);
  clasp.loop();
  ASSERT(calls == 1, "the callback fires once");
}

static void a_plain_reconnect_restores_subscriptions() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  clasp.subscribe("/a", onValue);
  clasp.subscribe("/b", onOther);
  clasp.unsubscribe("/b");
  ASSERT(reconnect(tcp, clasp), "connects");
  ASSERT(tcp.subscribes() == 1, "only the live subscription is sent again");
  calls = 0;
  tcp.set("/a", 2.0f);
  clasp.loop();
  ASSERT(calls == 1, "and delivers");
}

static void unsubscribe_while_disconnected_is_not_restored() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  clasp.subscribe("/a", onValue);
  clasp.disconnect();
  ASSERT(!clasp.unsubscribe("/a"), "nothing could be sent");
  ASSERT(reconnect(tcp, clasp), "connects");
  ASSERT(tcp.subscribes() == 0, "the subscription is gone");
}

static void two_callbacks_may_share_a_pattern() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  ASSERT(clasp.subscribe("/a", onValue), "first");
  ASSERT(clasp.subscribe("/a", onOther), "second");
  calls = otherCalls = 0;
  tcp.set("/a", 1.0f);
  clasp.loop();
  ASSERT(calls == 1 && otherCalls == 1, "both fire");
}

static void a_pattern_too_long_to_keep_is_refused() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  char pattern[ClaspClient::MAX_PATTERN + 1];
  memset(pattern, 'p', sizeof(pattern));
  pattern[0] = '/';
  pattern[ClaspClient::MAX_PATTERN] = '\0';
  ASSERT(!clasp.subscribe(pattern, onValue), "64 characters");
  pattern[ClaspClient::MAX_PATTERN - 1] = '\0';
  ASSERT(clasp.subscribe(pattern, onValue), "63 characters");
}

static void an_oversized_frame_in_pieces_is_skipped_whole() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  clasp.subscribe("/**", onValue);
  calls = 0;
  uint8_t piece[CLASP_TCP_PREFIX_SIZE + 100];
  memset(piece, 0xAA, sizeof(piece));
  ClaspCodec::writeTcpPrefix(piece, 1000);
  tcp.push(piece, sizeof(piece));
  clasp.loop();
  for (int i = 0; i < 9; i++) {
    tcp.push(piece + CLASP_TCP_PREFIX_SIZE, 100);
    clasp.loop();
  }
  tcp.set("/next", 5.0f);
  clasp.loop();
  ASSERT(calls == 1 && last == 5.0f, "the frame after it arrives");
}

// Valueless types cannot be measured, so nothing after one may be guessed at.
static void a_snapshot_stops_at_a_map() {
  ByteClient tcp;
  ClaspClient clasp(tcp);
  reconnect(tcp, clasp);
  clasp.subscribe("/**", onValue);
  calls = 0;
  std::vector<uint8_t> payload = {CLASP_MSG_SNAPSHOT, 0, 2, 0, 2, '/', 'a', CLASP_VAL_BOOL, 1};
  payload.insert(payload.end(), 9, 0);  // revision and option flags
  const uint8_t map[] = {0, 2, '/', 'm', 0x0B, 0, 1, 0, 1, 'k', CLASP_VAL_BOOL, 1};
  payload.insert(payload.end(), map, map + sizeof(map));
  payload.insert(payload.end(), 9, 0);
  tcp.frame(payload);
  clasp.loop();
  ASSERT(calls == 1, "only the entry before the map");
}

int main() {
  _clasp_reset_millis();
  subscribing_after_every_connect_does_not_pile_up();
  a_plain_reconnect_restores_subscriptions();
  unsubscribe_while_disconnected_is_not_restored();
  two_callbacks_may_share_a_pattern();
  a_pattern_too_long_to_keep_is_refused();
  an_oversized_frame_in_pieces_is_skipped_whole();
  a_snapshot_stops_at_a_map();
  if (failed == 0) printf("reconnect: ok\n");
  return failed == 0 ? 0 : 1;
}
