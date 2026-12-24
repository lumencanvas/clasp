"""A timeline travels as the PUBLISH value, a map (see clasp/timeline.py)."""

import asyncio

from clasp import Clasp, timeline_from, timeline_value

# The bytes the JavaScript codec writes for a Timeline PUBLISH to /show/fade
# (bindings/js/packages/clasp-core/tests/timeline.test.ts); the Rust codec
# tests read the same bytes. JavaScript sends every number as a float.
JS_FADE_PUBLISH = bytes.fromhex(
    "2080000a2f73686f772f66616465010b000200096b65796672616d65730a00020b0003000474"
    "696d65070000000000000000000576616c75650700000000000000000006656173696e6708"
    "00066c696e6561720b0003000474696d6507412e848000000000000576616c7565073ff000"
    "00000000000006656173696e67080008656173652d6f757400046c6f6f700101"
)

FADE = {
    "keyframes": [
        {"time": 0, "value": 0.0, "easing": "linear"},
        {"time": 1_000_000, "value": 1.0, "easing": "ease-out"},
    ],
    "loop": True,
}


def test_a_timeline_survives_the_value_form():
    full = timeline_value(
        [
            {"time": 0, "value": [255, 0, 0], "easing": "step"},
            {"time": 500_000, "value": 0.5, "easing": "cubic-bezier", "bezier": [0.25, 0.1, 0.25, 1]},
            {"time": 2_000_000, "value": "end"},
        ],
        loop=False,
        start_time=1_797_000_000_000_000,
        duration=3_000_000,
    )
    assert full["keyframes"][2]["easing"] == "linear"
    assert timeline_from(full) == full


def test_values_that_are_not_timelines_are_none():
    def frame(**k):
        return {"keyframes": [k]}

    for value in [
        1.0,
        None,
        {"value": 1},
        frame(value=1),
        frame(time=-1, value=1),
        frame(time=0.5, value=1),
        frame(time=True, value=1),
        frame(time=0, value=1, easing="bounce"),
        frame(time=0, value=1, bezier=[1.0]),
        {"keyframes": [], "loop": "yes"},
    ]:
        assert timeline_from(value) is None, value


def test_a_timeline_from_the_javascript_codec_is_read():
    client = Clasp("ws://unused")
    msg = client._decode_message_v3(JS_FADE_PUBLISH)
    assert msg["type"] == "PUBLISH"
    assert msg["signal"] == "timeline"
    assert timeline_from(msg["value"]) == FADE


def test_timeline_sends_the_keyframes_as_the_value():
    client = Clasp("ws://unused")
    sent = []

    async def capture(msg):
        sent.append(msg)

    client._send = capture
    asyncio.run(client.timeline("/show/fade", FADE["keyframes"], loop=True, start_time=7))
    payload = client._encode_message_v3(sent[0])
    back = client._decode_message_v3(payload)
    assert back["signal"] == "timeline"
    assert back["timestamp"] == 7
    assert timeline_from(back["value"]) == {**FADE, "start_time": 7}
