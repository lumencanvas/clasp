"""An event whose value is 0, False or an empty string reaches the
subscriber as that value, not as None."""

from clasp import Clasp


async def test_falsy_event_values_are_kept():
    client = Clasp("ws://unused")

    async def send(msg):
        pass

    client._send = send
    seen = []
    client.subscribe("/ev/**", lambda value, address: seen.append(value))
    for value in (0, False, "", 0.0):
        client._handle_message({"type": "PUBLISH", "address": "/ev/x", "value": value})
    client._handle_message({"type": "PUBLISH", "address": "/ev/x", "payload": 7})
    assert seen == [0, False, "", 0.0, 7]
    assert [type(v) for v in seen[:4]] == [int, bool, str, float]
