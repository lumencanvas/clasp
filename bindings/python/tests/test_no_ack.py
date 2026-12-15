"""ACKs for SET.

The client lists the `noack` feature in HELLO, so a router 5.0 or later sends
no ACK for a SET or BUNDLE that succeeds; the client never read them.
"""

from clasp import Clasp


def test_hello_asks_for_no_acks_and_for_get_misses():
    client = Clasp("ws://unused", features=["param"])
    assert client._hello_features() == ["param", "notfound", "noack"]
    # A feature the caller listed is not repeated.
    client = Clasp("ws://unused", features=["noack"])
    assert client._hello_features() == ["noack", "notfound"]


def test_encodes_noack_in_bit_0x02_as_rust_does():
    client = Clasp("ws://unused")
    payload = client._encode_message_v3(
        {"type": "HELLO", "version": 2, "name": "c", "features": ["param", "noack"], "token": None}
    )
    # HELLO type, version, then the feature byte.
    assert payload[2] == 0x80 | 0x02
