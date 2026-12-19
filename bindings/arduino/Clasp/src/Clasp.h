#ifndef CLASP_H
#define CLASP_H

// Sizes of `ClaspClient`. Define them before including this header, or as
// build flags, to override. They are safe to differ between a sketch and the
// library build: the library itself (ClaspClientBase) never uses them, the
// buffers live in the template below, which the sketch compiles.
#ifndef CLASP_MAX_PACKET_SIZE
#define CLASP_MAX_PACKET_SIZE 256
#endif

#ifndef CLASP_MAX_SUBSCRIPTIONS
#define CLASP_MAX_SUBSCRIPTIONS 4
#endif

#ifndef CLASP_KEEPALIVE_MS
#define CLASP_KEEPALIVE_MS 15000
#endif

#ifdef ARDUINO
#include <Arduino.h>
#include <Client.h>
#else
// Desktop build: provide a minimal Client interface for testing
#include <cstdint>
#include <cstddef>
class Client {
public:
  virtual int connect(const char* host, uint16_t port) = 0;
  virtual size_t write(const uint8_t* buf, size_t size) = 0;
  virtual int available() = 0;
  virtual int read(uint8_t* buf, size_t size) = 0;
  virtual uint8_t connected() = 0;
  virtual void stop() = 0;
  virtual ~Client() {}
};
#endif

#include "ClaspCodec.h"

// The client without its buffers. Its layout must not depend on any
// configuration macro: it is shared by the library and the sketch. Use
// `ClaspClient` or `ClaspClientSized`.
class ClaspClientBase {
public:
  typedef void (*MessageCallback)(const char* address, ClaspValue value);

  // Longest subscription pattern, with its terminating zero
  static const size_t MAX_PATTERN = 64;

  // Connection. Subscriptions made before are kept, and sent again here.
  bool connect(const char* host, uint16_t port = 7330, const char* name = nullptr);
  bool connected();
  void disconnect();

  // Publishing
  bool set(const char* address, float value);
  bool set(const char* address, int32_t value);
  bool set(const char* address, const char* value);
  bool set(const char* address, bool value);
  bool emit(const char* address);
  bool emit(const char* address, float value);
  bool stream(const char* address, float value);

  // Subscriptions. Subscribing a pattern and callback already subscribed
  // does nothing and returns true. `unsubscribe` while disconnected returns
  // false but still drops the subscription, so it is not sent on reconnect.
  bool subscribe(const char* pattern, MessageCallback callback);
  bool unsubscribe(const char* pattern);

  // Must be called in loop()
  bool loop();

protected:
  struct Subscription {
    char pattern[MAX_PATTERN];
    MessageCallback callback;
    uint32_t subId;
    bool active;
  };

  // The buffers and subscriptions belong to the derived class.
  ClaspClientBase(Client& client, uint8_t* txBuf, uint8_t* rxBuf, uint16_t bufSize,
                  Subscription* subs, uint8_t maxSubs, unsigned long keepaliveMs);

private:
  Client* _client;
  bool _connected;
  bool _welcomed;

  // Send/receive buffers, _bufSize bytes each
  uint8_t* _txBuf;
  uint8_t* _rxBuf;
  uint16_t _bufSize;
  uint16_t _rxPos;

  // Receive state machine for TCP length-prefixed framing
  // TCP sends: [4-byte u32 BE frame_len][CLASP frame bytes]
  enum RxState : uint8_t { WAIT_TCP_PREFIX, WAIT_FRAME, SKIP_FRAME };
  RxState _rxState;
  uint32_t _rxFrameLen; // expected frame length from TCP prefix; in SKIP_FRAME, bytes left

  // Subscriptions
  Subscription* _subs;
  uint8_t _maxSubs;
  uint32_t _nextSubId;

  // Keepalive, 0 = off
  unsigned long _keepaliveMs;
  unsigned long _lastActivity;

  // Points into the derived object, so it must not be copied
  ClaspClientBase(const ClaspClientBase&);
  ClaspClientBase& operator=(const ClaspClientBase&);

  // Internal
  bool sendFrame(const uint8_t* buf, size_t len);
  bool sendSubscribe(const char* pattern, uint32_t subId);
  void processMessage(const uint8_t* payload, uint16_t len);
  void dispatchMessage(uint8_t msgType, const char* address, uint16_t addrLen,
                       const ClaspValue& value);
};

// A client with its own sizes, for a sketch with clients of different sizes:
//   ClaspClientSized<512, 8> clasp(tcp);
template <uint16_t PacketSize, uint8_t MaxSubscriptions,
          unsigned long KeepaliveMs = CLASP_KEEPALIVE_MS>
class ClaspClientSized : public ClaspClientBase {
  static_assert(PacketSize >= 96, "CLASP_MAX_PACKET_SIZE must be at least 96: "
                                  "the router's WELCOME has to fit");
  static_assert(MaxSubscriptions >= 1, "CLASP_MAX_SUBSCRIPTIONS must be at least 1");

public:
  explicit ClaspClientSized(Client& client)
    : ClaspClientBase(client, _tx, _rx, PacketSize, _slots, MaxSubscriptions, KeepaliveMs)
    , _slots() {}

private:
  uint8_t _tx[PacketSize];
  uint8_t _rx[PacketSize];
  Subscription _slots[MaxSubscriptions];
};

typedef ClaspClientSized<CLASP_MAX_PACKET_SIZE, CLASP_MAX_SUBSCRIPTIONS, CLASP_KEEPALIVE_MS>
  ClaspClient;

#endif // CLASP_H
