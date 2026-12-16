"""What the router says about itself in WELCOME, kept per connection."""

import asyncio

import msgpack
import websockets

from clasp import Clasp, ServerInfo


def _frame(msg):
    """A frame holding `msg` as MessagePack, which the client decodes as is."""
    payload = msgpack.packb(msg)
    return bytes([0x53, 0x00, len(payload) >> 8, len(payload) & 0xFF]) + payload


def test_server_is_none_before_connecting():
    assert Clasp("ws://unused").server is None


async def test_server_holds_the_last_welcome():
    async def handle(ws):
        await ws.recv()  # HELLO
        welcome = {"type": "WELCOME", "version": 1, "session": "s", "name": "r1", "time": 0,
                   "features": ["param", "resume", "getid"]}
        await ws.send(_frame(welcome))
        await ws.wait_closed()

    server = await websockets.serve(handle, "127.0.0.1", 0, subprotocols=["clasp"])
    try:
        port = server.sockets[0].getsockname()[1]
        c = Clasp(f"ws://127.0.0.1:{port}", reconnect=False)
        await c.connect()
        assert c.server == ServerInfo("r1", 1, ["param", "resume", "getid"])
        assert "resume" in c.server.features
        await c.close()
    finally:
        server.close()
        await server.wait_closed()
