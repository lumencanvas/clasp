"""A GET ends with its own reply.

A router whose WELCOME lists `getid` echoes each GET's id, so a SNAPSHOT
sent for another reason (after WELCOME, after a SUBSCRIBE), which can hold a
value older than one the client has written since, does not answer it.
Against a router without `getid` a GET carries no id and ends with the next
snapshot entry for its address, as in 4.5.
"""

import asyncio
import struct

import msgpack
import pytest
import websockets

from clasp import Clasp, NotFoundError, RouterError
from clasp.gets import decode_correlation


@pytest.fixture
async def client():
    c = Clasp("ws://unused")
    c.sent = []

    async def send(msg):
        c.sent.append(msg)

    c._send = send
    c._connected = True
    return c


def correlated(c, yes=True):
    c._gets.welcome(["param", "getid"] if yes else ["param"])
    return c


def snapshot(value, correlation_id=None):
    msg = {"type": "SNAPSHOT", "params": [{"address": "/x", "value": value, "revision": value}]}
    if correlation_id is not None:
        msg["correlationId"] = correlation_id
    return msg


async def started(c, *addresses):
    """Start a GET of each address; return the tasks and the ids they sent."""
    tasks = [asyncio.ensure_future(c.get(a)) for a in addresses]
    await asyncio.sleep(0)
    return tasks, [m.get("correlationId") for m in c.sent if m["type"] == "GET"]


# The wire, byte for byte as the Rust and JS codecs write it.

def test_a_get_without_an_id_is_encoded_as_in_4_5():
    c = Clasp("ws://unused")
    assert c._encode_message_v3({"type": "GET", "address": "/a"}) == bytes([0x22, 0, 2]) + b"/a"


def test_a_get_with_an_id_ends_with_flags_and_the_id():
    c = Clasp("ws://unused")
    payload = c._encode_message_v3({"type": "GET", "address": "/a", "correlationId": 0x01020304})
    assert payload[5:] == bytes([0x01, 1, 2, 3, 4])
    assert decode_correlation(payload, 5) == 0x01020304
    assert decode_correlation(payload[:5], 5) is None


def test_decodes_a_snapshot_id_an_error_id_and_getid():
    c = Clasp("ws://unused")
    # SNAPSHOT: one param /x = Int 1 (vtype 0x04 i32), revision 1, no options, id 7.
    snap = bytes([0x23, 0, 1, 0, 2]) + b"/x" + bytes([0x04]) + struct.pack(">i", 1)
    snap += struct.pack(">Q", 1) + bytes([0]) + bytes([0x01]) + struct.pack(">I", 7)
    assert c._decode_message_v3(snap)["correlationId"] == 7
    assert "correlationId" not in c._decode_message_v3(snap[:-5])
    # ERROR 301 with address /x and correlation id 9.
    err = bytes([0x51]) + struct.pack(">H", 301) + bytes([0, 1]) + b"m" + bytes([0x03, 0, 2]) + b"/x"
    err += struct.pack(">I", 9)
    assert c._decode_message_v3(err)["correlationId"] == 9
    # WELCOME with param and getid.
    welcome = bytes([0x02, 1, 0x80 | 0x01]) + struct.pack(">Q", 0) + bytes([0, 1]) + b"s"
    welcome += bytes([0, 1]) + b"r" + bytes([0, 0])
    assert c._decode_message_v3(welcome)["features"] == ["param", "getid"]


# The client.

async def test_a_get_ignores_a_snapshot_that_is_not_its_reply(client):
    (task,), (get_id,) = await started(correlated(client), "/x")
    assert get_id is not None
    client._handle_message(snapshot(1))
    client._handle_message(snapshot(1, get_id + 1))
    await asyncio.sleep(0)
    assert not task.done()
    client._handle_message(snapshot(2, get_id))
    assert await task == 2


async def test_concurrent_gets_of_one_address_each_get_their_reply(client):
    (a, b), (id_a, id_b) = await started(correlated(client), "/x", "/x")
    client._handle_message(snapshot(20, id_b))
    client._handle_message(snapshot(10, id_a))
    assert (await a, await b) == (10, 20)


async def test_a_refused_get_fails_at_once(client):
    errors = []
    client.on_error(errors.append)
    (task,), (get_id,) = await started(correlated(client), "/x")
    client._handle_message(
        {"type": "ERROR", "code": 301, "message": "denied", "address": "/x", "correlationId": get_id}
    )
    with pytest.raises(RouterError, match="301"):
        await asyncio.wait_for(task, 1.0)
    assert len(errors) == 1, "still reported to on_error"


async def test_a_miss_with_its_id_raises_not_found(client):
    (task,), (get_id,) = await started(correlated(client), "/x")
    client._handle_message(
        {"type": "ERROR", "code": 201, "message": "none", "address": "/x", "correlationId": get_id}
    )
    with pytest.raises(NotFoundError):
        await asyncio.wait_for(task, 1.0)


async def test_without_getid_a_get_carries_no_id_and_takes_the_next_entry(client):
    (a, b), ids = await started(correlated(client, False), "/x", "/x")
    assert ids == [None, None]
    client._handle_message(snapshot(5))
    assert (await a, await b) == (5, 5)


def _frame(msg):
    """A frame holding `msg` as MessagePack, which the client decodes as is."""
    payload = msgpack.packb(msg)
    return bytes([0x53, 0x00, len(payload) >> 8, len(payload) & 0xFF]) + payload


async def test_a_get_waiting_when_the_connection_drops_is_asked_again():
    connections = 0
    ids = []

    async def handle(ws):
        nonlocal connections
        connections += 1
        await ws.recv()  # HELLO
        await ws.send(_frame({"type": "WELCOME", "session": "s", "time": 0, "features": ["getid"]}))
        async for data in ws:
            if data[4] != 0x22:
                continue
            address_len = struct.unpack_from(">H", data, 5)[0]
            get_id = decode_correlation(data, 7 + address_len)
            ids.append(get_id)
            if connections == 1:
                await ws.close()
                return
            await ws.send(_frame(snapshot(3, get_id)))

    server = await websockets.serve(handle, "127.0.0.1", 0, subprotocols=["clasp"])
    try:
        port = server.sockets[0].getsockname()[1]
        c = Clasp(f"ws://127.0.0.1:{port}", reconnect_interval=0.02)
        await c.connect()
        assert await asyncio.wait_for(c.get("/x"), 3.0) == 3
        assert len(ids) == 2 and ids[0] is not None and ids[0] == ids[1], ids
        await c.close()
    finally:
        server.close()
        await server.wait_closed()
