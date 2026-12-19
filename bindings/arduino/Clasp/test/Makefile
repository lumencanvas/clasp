CXX = g++
CXXFLAGS = -std=c++17 -Wall -Wextra -g -I../src
SRC_DIR = ../src

CODEC_SRCS = $(SRC_DIR)/ClaspCodec.cpp
CLIENT_SRCS = $(SRC_DIR)/ClaspCodec.cpp $(SRC_DIR)/Clasp.cpp

# A layout that differs between translation units must not go unnoticed
ASAN = -fsanitize=address,undefined -fno-sanitize-recover=undefined

.PHONY: all test test-integration clean

all: test_codec test_framing test_client test_reconnect test_sizes_large test_sizes_small

test_codec: test_codec.cpp $(CODEC_SRCS)
	$(CXX) $(CXXFLAGS) -o $@ $^

test_framing: test_framing.cpp $(CODEC_SRCS)
	$(CXX) $(CXXFLAGS) -o $@ $^

test_client: test_client.cpp $(CLIENT_SRCS)
	$(CXX) $(CXXFLAGS) -o $@ $^

test_reconnect: test_reconnect.cpp mock_client.h $(CLIENT_SRCS)
	$(CXX) $(CXXFLAGS) $(ASAN) -o $@ test_reconnect.cpp $(CLIENT_SRCS)

test_sizes_large: test_sizes.cpp mock_client.h $(CLIENT_SRCS)
	$(CXX) $(CXXFLAGS) $(ASAN) -o $@ test_sizes.cpp $(CLIENT_SRCS)

test_sizes_small: test_sizes.cpp mock_client.h $(CLIENT_SRCS)
	$(CXX) $(CXXFLAGS) $(ASAN) -DSMALL -o $@ test_sizes.cpp $(CLIENT_SRCS)

test_integration: test_integration.cpp $(CLIENT_SRCS)
	$(CXX) $(CXXFLAGS) -o $@ $^

test: all
	@echo ""
	@echo "--- Codec Tests ---"
	@./test_codec
	@echo ""
	@echo "--- Framing Tests ---"
	@./test_framing
	@echo ""
	@echo "--- Client Tests ---"
	@./test_client
	@echo ""
	@echo "--- Reconnect and Sizes Tests ---"
	@./test_reconnect
	@./test_sizes_large
	@./test_sizes_small
	@echo ""
	@echo "=== All unit tests complete ==="

test-integration: test_integration
	@echo ""
	@echo "--- Integration Tests ---"
	@./test_integration

test-all: test test-integration

clean:
	rm -rf test_codec test_framing test_client test_integration \
		test_reconnect test_sizes_large test_sizes_small *.dSYM
