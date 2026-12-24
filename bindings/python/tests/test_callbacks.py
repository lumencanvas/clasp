"""Callbacks and the blocking run(): async callbacks are awaited, a
subscription can be made before there is an event loop, and run()
connects and returns when the connection ends."""

import asyncio
import threading

import pytest

from clasp import Clasp

from .test_reconnect import WELCOME, FakeRouter, _error
from .test_replay import _until


def test_subscribe_before_connect_needs_no_event_loop():
    c = Clasp("ws://unused")

    @c.on("/a/*")
    def on_a(value, address):
        pass

    sub = c.subscribe_resumable("/log/**", lambda v, a: None)
    sub.unsubscribe()
    assert [p for p, _ in c._subscriptions.values()] == ["/a/*"]


async def test_an_async_callback_is_awaited():
    c = Clasp("ws://unused")
    got = []

    @c.on("/x")
    async def on_x(value, address):
        await asyncio.sleep(0)
        got.append((address, value))

    c._handle_message({"type": "SET", "address": "/x", "value": 1, "revision": 1})
    assert await _until(lambda: got == [("/x", 1)], timeout=2)


async def test_an_async_callback_that_raises_goes_to_on_error():
    c = Clasp("ws://unused")
    errors = []
    c.on_error(errors.append)

    async def boom(value, address):
        raise ValueError("boom")

    c.subscribe("/x", boom)
    c._handle_message({"type": "SET", "address": "/x", "value": 1, "revision": 1})
    assert await _until(lambda: errors, timeout=2)
    assert isinstance(errors[0], ValueError)


async def test_an_async_connection_hook_is_awaited():
    async with FakeRouter([WELCOME], hold=1.0) as router:
        c = Clasp(router.url, reconnect=False)
        connected = []

        async def hook():
            await asyncio.sleep(0)
            connected.append(1)

        c.on_connect(hook)
        await c.connect()
        assert await _until(lambda: connected == [1], timeout=2)
        await c.close()


async def test_run_connects_and_returns_when_the_connection_ends():
    async with FakeRouter([WELCOME], hold=0.2) as router:
        c = Clasp(router.url, reconnect=False)
        connects = []
        c.on_connect(lambda: connects.append(1))

        @c.on("/a")
        def on_a(value, address):
            pass

        # run() blocks, so it gets a thread with no event loop of its own.
        thread = threading.Thread(target=c.run, daemon=True)
        thread.start()
        assert await _until(lambda: not thread.is_alive(), timeout=5), "run() returned"
        assert connects == [1]
        assert router.connections == 1


async def test_run_keeps_going_across_a_reconnect():
    # Connected, dropped, reconnected, dropped, then the token is refused.
    async with FakeRouter([WELCOME, WELCOME, _error(300)], hold=0.1) as router:
        c = Clasp(router.url, reconnect_interval=0.02)
        connects = []
        c.on_connect(lambda: connects.append(1))
        thread = threading.Thread(target=c.run, daemon=True)
        thread.start()
        assert await _until(lambda: not thread.is_alive(), timeout=5), "run() returned"
        assert connects == [1, 1]
        assert router.connections == 3


async def test_max_rate_is_taken_as_max_rate():
    c = Clasp("ws://unused")
    sent = []

    async def send(msg):
        sent.append(msg)

    c._send = send
    c._connected = True
    c.subscribe("/s/**", lambda v, a: None, max_rate=30, epsilon=0.5)
    await asyncio.sleep(0)
    assert sent[-1]["options"] == {"maxRate": 30, "epsilon": 0.5}


async def test_a_bundle_entry_it_cannot_read_is_refused():
    c = Clasp("ws://unused")
    sent = []

    async def send(msg):
        sent.append(msg)

    c._send = send
    c._connected = True
    with pytest.raises(ValueError, match="bundle entry"):
        await c.bundle([{"set": ["/a", 1]}, {"address": "/b", "value": 2}])
    assert sent == []
    await c.bundle([{"set": ["/a", 1]}, {"emit": ["/e", {"x": 1}]}])
    assert [m["type"] for m in sent[0]["messages"]] == ["SET", "PUBLISH"]
