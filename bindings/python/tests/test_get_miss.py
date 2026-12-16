"""GET on an address with no value.

The client lists the `notfound` feature in HELLO; a router 5.0 or later then
answers a GET miss with ERROR 201, which fails that GET at once with
NotFoundError instead of after the timeout.
"""

import asyncio
import os
import socket
import subprocess
import tempfile
import time
from pathlib import Path

import pytest

from clasp import Clasp, ClaspError, NotFoundError, RouterError, TokenRefusedError


@pytest.fixture
async def client():
    c = Clasp("ws://unused")
    c.sent = []

    async def send(msg):
        c.sent.append(msg)

    c._send = send
    c._connected = True
    return c


async def test_encodes_notfound_in_bit_0x01_as_rust_does(client):
    payload = client._encode_message_v3(
        {"type": "HELLO", "version": 2, "name": "c", "features": ["param", "notfound"], "token": None}
    )
    # HELLO type, version, then the feature byte.
    assert payload[2] == 0x80 | 0x01


async def test_a_get_miss_raises_not_found_at_once(client, capsys):
    pending = asyncio.ensure_future(client.get("/nothing/here"))
    await asyncio.sleep(0)
    client._handle_message({"type": "ERROR", "code": 201, "message": "No value", "address": "/nothing/here"})
    with pytest.raises(NotFoundError, match="No value at /nothing/here"):
        await asyncio.wait_for(pending, 1.0)
    assert issubclass(NotFoundError, ClaspError)
    assert "CLASP error" not in capsys.readouterr().out
    assert client._gets.requests() == []


async def test_other_errors_go_to_on_error(client, capsys):
    errors = []
    client.on_error(errors.append)
    client._handle_message({"type": "ERROR", "code": 301, "message": "denied", "address": "/x"})
    assert len(errors) == 1
    assert isinstance(errors[0], RouterError) and isinstance(errors[0], ClaspError)
    assert (errors[0].code, errors[0].address) == (301, "/x")
    assert str(errors[0]) == "CLASP error 301: denied (/x)"
    assert capsys.readouterr().out == ""


async def test_an_error_nobody_handles_is_logged(client, caplog, capsys):
    client._handle_message({"type": "ERROR", "code": 429, "message": "slow down"})
    assert "CLASP error 429: slow down" in caplog.text
    assert capsys.readouterr().out == ""


def test_a_refused_token_is_a_router_error():
    assert issubclass(TokenRefusedError, RouterError)


RELAY_BIN = Path(
    os.environ.get(
        "CLASP_RELAY_BIN",
        Path(__file__).resolve().parents[3] / "deploy/relay/target/debug/clasp-relay",
    )
)


def _free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@pytest.mark.skipif(not RELAY_BIN.exists(), reason="relay binary not built")
async def test_a_get_miss_fails_at_once_against_the_relay():
    port = _free_port()
    with tempfile.TemporaryDirectory() as cwd:
        relay = subprocess.Popen(
            [str(RELAY_BIN), "--host", "127.0.0.1", "--ws-port", str(port)],
            cwd=cwd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                with socket.socket() as s:
                    if s.connect_ex(("127.0.0.1", port)) == 0:
                        break
                await asyncio.sleep(0.05)
            c = Clasp(f"ws://127.0.0.1:{port}", reconnect=False)
            await c.connect()
            started = time.monotonic()
            with pytest.raises(NotFoundError):
                await c.get("/nothing/here")
            assert time.monotonic() - started < 2.0
            await c.set("/here", 1.5)
            await asyncio.sleep(0.1)
            reader = Clasp(f"ws://127.0.0.1:{port}", reconnect=False)
            await reader.connect()
            assert await reader.get("/here") == 1.5
            await c.close()
            await reader.close()
        finally:
            relay.terminate()
            relay.wait()
