"""A client that keeps running when an app's callback misbehaves, a frame
cannot be read or one subscription cannot be sent again."""

import asyncio
import socket
import subprocess
import tempfile

import pytest

from clasp import Clasp

from .test_replay import RELAY_BIN, _free_port, _until


@pytest.fixture
async def client():
    c = Clasp("ws://unused")
    c.sent = []

    async def send(msg):
        if msg.get("pattern") == "/bad/**":
            raise ValueError("cannot encode")
        c.sent.append(msg)

    c._send = send
    c._connected = True
    return c


def test_a_float_max_rate_encodes():
    c = Clasp("ws://unused")
    data = c._encode({"type": "SUBSCRIBE", "id": 1, "pattern": "/a", "options": {"maxRate": 30.0}})
    assert c._encode({"type": "SUBSCRIBE", "id": 1, "pattern": "/a", "options": {"maxRate": 30}}) == data


async def test_one_subscription_that_cannot_be_sent_does_not_stop_the_rest(client):
    errors = []
    client.on_error(errors.append)
    client.subscribe("/a/**", lambda v, a: None)
    client.subscribe("/bad/**", lambda v, a: None)
    client.subscribe("/c/**", lambda v, a: None)
    await asyncio.sleep(0)
    client.sent.clear()
    await client._resubscribe_all()
    assert [m["pattern"] for m in client.sent] == ["/a/**", "/c/**"]
    assert len(errors) == 1


class FakeSocket:
    """Hands out the given frames, then waits forever."""

    def __init__(self, frames):
        self.frames = list(frames)

    async def recv(self):
        if self.frames:
            return self.frames.pop(0)
        await asyncio.Event().wait()


async def test_a_frame_that_cannot_be_read_does_not_end_the_connection():
    c = Clasp("ws://unused")
    errors, got = [], []
    c.on_error(errors.append)
    c.subscribe("/x", lambda v, a: got.append(v))
    await asyncio.sleep(0)
    good = c._encode({"type": "SET", "address": "/x", "value": 1, "revision": 1})
    c._ws = FakeSocket([b"\xff\x00", good])
    c._connected = True
    task = asyncio.create_task(c._receive_loop())
    assert await _until(lambda: got == [1], timeout=2)
    assert len(errors) == 1
    assert c.connected
    task.cancel()


@pytest.mark.skipif(not RELAY_BIN.exists(), reason="relay binary not built")
async def test_a_callback_that_raises_does_not_stop_the_reconnect():
    port = _free_port()
    with tempfile.TemporaryDirectory() as cwd:
        relay = subprocess.Popen(
            [str(RELAY_BIN), "--host", "127.0.0.1", "--ws-port", str(port)],
            cwd=cwd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:

            def listening():
                with socket.socket() as s:
                    return s.connect_ex(("127.0.0.1", port)) == 0

            assert await _until(listening)
            url = f"ws://127.0.0.1:{port}"
            c = Clasp(url, reconnect=True, reconnect_interval=0.2)
            connects = []
            c.on_connect(lambda: connects.append(1))
            # Takes no argument, so calling it with the reason raises.
            c.on_disconnect(lambda: None)
            await c.connect()
            await c._ws.close()
            assert await _until(lambda: len(connects) == 2), "reconnected"
            assert c.connected
            await c.close()
        finally:
            relay.terminate()
            relay.wait(timeout=10)
