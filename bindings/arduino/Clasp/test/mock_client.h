// A byte-level mock of an Arduino Client, shared by the newer tests.
#ifndef CLASP_TEST_MOCK_CLIENT_H
#define CLASP_TEST_MOCK_CLIENT_H

#include <cstring>
#include <vector>

#include "../src/Clasp.h"

class ByteClient : public Client {
public:
  std::vector<uint8_t> tx;
  std::vector<uint8_t> rx;
  bool up = false;

  int connect(const char*, uint16_t) override {
    up = true;
    return 1;
  }
  size_t write(const uint8_t* buf, size_t size) override {
    tx.insert(tx.end(), buf, buf + size);
    return size;
  }
  int available() override { return (int)rx.size(); }
  int read(uint8_t* buf, size_t size) override {
    size_t n = size < rx.size() ? size : rx.size();
    if (n == 0) return 0;
    memcpy(buf, rx.data(), n);
    rx.erase(rx.begin(), rx.begin() + n);
    return (int)n;
  }
  uint8_t connected() override { return up ? 1 : 0; }
  void stop() override { up = false; }

  // The connection drops: nothing in flight survives.
  void drop() {
    up = false;
    tx.clear();
    rx.clear();
  }

  void push(const uint8_t* data, size_t len) { rx.insert(rx.end(), data, data + len); }

  // One frame: TCP prefix, CLASP header, payload.
  void frame(const std::vector<uint8_t>& payload) {
    uint8_t head[CLASP_TCP_PREFIX_SIZE + CLASP_FRAME_HEADER_SIZE];
    ClaspCodec::writeTcpPrefix(head, CLASP_FRAME_HEADER_SIZE + payload.size());
    ClaspCodec::writeFrameHeader(head + CLASP_TCP_PREFIX_SIZE, (uint16_t)payload.size());
    push(head, sizeof(head));
    push(payload.data(), payload.size());
  }

  void welcome() {
    // version, features, time, then empty session, name and token
    std::vector<uint8_t> payload(17, 0);
    payload[0] = CLASP_MSG_WELCOME;
    payload[1] = CLASP_PROTOCOL_VERSION;
    payload[2] = 0xE0;
    frame(payload);
  }

  template <typename T>
  void set(const char* address, T value) {
    uint8_t buf[1024];
    size_t len = ClaspCodec::buildSetFrame(buf, sizeof(buf), address, value);
    push(buf, len);
  }

  // SUBSCRIBE frames sent so far.
  int subscribes() const {
    int count = 0;
    for (size_t pos = 0; pos + 8 < tx.size();) {
      if (tx[pos + 8] == CLASP_MSG_SUBSCRIBE) count++;
      pos += CLASP_TCP_PREFIX_SIZE + ClaspCodec::readTcpPrefix(tx.data() + pos);
    }
    return count;
  }
};

#endif
