"""Reconnecting after the connection drops: the client keeps trying with a
growing delay, and stops when the router refuses its token."""

import asyncio
import socket
import subprocess
import tempfile

import msgpack
import pytest
import websockets

from clasp import Clasp, ClaspError, TokenRefusedError

from .test_replay import RELAY_BIN, _free_port, _until


def _frame(msg):
    """A frame holding `msg` as MessagePack, which the client decodes as is."""
    payload = msgpack.packb(msg)
    return bytes([0x53, 0x00, len(payload) >> 8, len(payload) & 0xFF]) + payload


WELCOME = _frame({"type": "WELCOME", "session": "s1", "time": 0})


def _error(code):
    return _frame({"type": "ERROR", "code": code, "message": "refused"})


class FakeRouter:
    """Answers each connection's HELLO with the next of `replies` (the last
    one repeats), then closes the connection after `hold` seconds."""

    def __init__(self, replies, hold=0.0):
        self.replies = list(replies)
        self.hold = hold
        self.connections = 0

    async def handle(self, ws):
        self.connections += 1
        reply = self.replies[min(self.connections, len(self.replies)) - 1]
        await ws.recv()
        await ws.send(reply)
        await asyncio.sleep(self.hold)
        await ws.close()

    async def __aenter__(self):
        self.server = await websockets.serve(self.handle, "127.0.0.1", 0, subprotocols=["clasp"])
        port = self.server.sockets[0].getsockname()[1]
        self.url = f"ws://127.0.0.1:{port}"
        return self

    async def __aexit__(self, *exc):
        self.server.close()
        await self.server.wait_closed()


async def test_connect_with_a_refused_token_raises_token_refused():
    async with FakeRouter([_error(300)]) as router:
        c = Clasp(router.url, reconnect=False)
        with pytest.raises(TokenRefusedError) as refused:
            await c.connect()
        assert refused.value.code == 300
        assert isinstance(refused.value, ClaspError)
        assert not c.connected


async def test_a_refused_token_stops_the_reconnect():
    # Connected once, then the token expires: every later HELLO gets 302.
    async with FakeRouter([WELCOME, _error(302)], hold=0.1) as router:
        c = Clasp(router.url, reconnect_interval=0.02)
        errors = []
        c.on_error(errors.append)
        await c.connect()
        assert await _until(lambda: errors, timeout=5), "the refusal is reported"
        assert isinstance(errors[0], TokenRefusedError)
        assert errors[0].code == 302
        await asyncio.sleep(0.3)
        assert router.connections == 2, "no attempt after the refusal"
        assert not c.connected
        await c.close()


async def test_reconnect_gives_up_after_max_attempts():
    c = Clasp(f"ws://127.0.0.1:{_free_port()}", reconnect_interval=0.01, max_reconnect_attempts=3)
    errors = []
    c.on_error(errors.append)
    await asyncio.wait_for(c._reconnect(), timeout=5)
    assert [str(e) for e in errors] == ["Max reconnect attempts (3) reached"]
    assert not c.connected


async def test_close_stops_the_reconnect():
    async with FakeRouter([WELCOME], hold=0.05) as router:
        c = Clasp(router.url, reconnect_interval=0.5)
        await c.connect()
        assert await _until(lambda: not c.connected, timeout=5)
        await c.close()
        await asyncio.sleep(0.8)
        assert router.connections == 1


@pytest.mark.skipif(not RELAY_BIN.exists(), reason="relay binary not built")
async def test_reconnect_keeps_trying_until_the_relay_is_back():
    port = _free_port()

    def start(cwd):
        return subprocess.Popen(
            [str(RELAY_BIN), "--host", "127.0.0.1", "--ws-port", str(port)],
            cwd=cwd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

    def listening():
        with socket.socket() as s:
            return s.connect_ex(("127.0.0.1", port)) == 0

    with tempfile.TemporaryDirectory() as cwd:
        relay = start(cwd)
        try:
            assert await _until(listening)
            c = Clasp(f"ws://127.0.0.1:{port}", reconnect_interval=0.1)
            connects = []
            c.on_connect(lambda: connects.append(1))
            await c.connect()
            relay.terminate()
            relay.wait(timeout=10)
            # Several attempts fail while the relay is down.
            await asyncio.sleep(1.0)
            assert not c.connected
            relay = start(cwd)
            assert await _until(lambda: len(connects) == 2), "reconnected once the relay was back"
            assert c.connected
            await c.close()
        finally:
            relay.terminate()
            relay.wait(timeout=10)
