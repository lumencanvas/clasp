"""Event replay: resumable subscriptions and the LOGGED message.

The byte strings come from the Rust codec (clasp-core 4.5).
"""

import pytest

from clasp import Clasp, RESUME_FROM_PRESENT

LOGGED_HEX = "250000000000000a0b3000072f636861742f610108000268690000000000000063"
WELCOME_HEX = "0201c200000000000000050001730001720000"


@pytest.fixture
async def client():
    c = Clasp("ws://unused")
    c.sent = []

    async def send(msg):
        c.sent.append(msg)

    c._send = send
    c._connected = True
    return c


def logged(seq, address):
    return {"type": "LOGGED", "seq": seq, "publish": {"type": "PUBLISH", "address": address, "value": 1}}


def ack(sub_id, address, revision):
    return {"type": "ACK", "address": address, "revision": revision, "correlationId": sub_id}


def recorder():
    seen = []
    return seen, (lambda tag: (lambda value, address: seen.append(f"{tag} {address}")))


async def test_decodes_logged_from_rust(client):
    msg = client._decode_message_v3(bytes.fromhex(LOGGED_HEX))
    assert msg["type"] == "LOGGED"
    assert msg["seq"] == 0x0A0B
    assert msg["publish"]["address"] == "/chat/a"
    assert msg["publish"]["value"] == "hi"
    assert msg["publish"]["timestamp"] == 99


async def test_decodes_the_resume_feature_from_rust(client):
    msg = client._decode_message_v3(bytes.fromhex(WELCOME_HEX))
    assert msg["features"] == ["param", "event", "resume"]


async def test_encodes_resume_as_rust_does(client):
    payload = client._encode_message_v3(
        {"type": "SUBSCRIBE", "id": 7, "pattern": "/chat/**", "options": {"resume": RESUME_FROM_PRESENT}}
    )
    assert payload.hex() == "100000000700082f636861742f2a2aff10ffffffffffffffff"
    without = client._encode_message_v3({"type": "SUBSCRIBE", "id": 7, "pattern": "/chat/**"})
    assert without.hex() == "100000000700082f636861742f2a2aff00"


async def test_decodes_an_ack_with_its_correlation_id(client):
    # ACK {address: "/chat/**", revision: 30, correlation_id: 7}
    data = bytes.fromhex("5013" "00082f636861742f2a2a" "000000000000001e" "00000007")
    assert client._decode_message_v3(data) == {
        "type": "ACK",
        "address": "/chat/**",
        "revision": 30,
        "correlationId": 7,
    }


async def test_drops_events_at_or_below_the_cursor(client):
    seen, record = recorder()
    sub = client.subscribe_resumable("/chat/**", record("a"), after=5)
    for seq, address in [(5, "/chat/a"), (6, "/chat/b"), (6, "/chat/b"), (4, "/chat/c"), (7, "/lights/1")]:
        client._handle_message(logged(seq, address))
    assert seen == ["a /chat/b"]
    assert sub.cursor() == 6


async def test_asks_to_start_from_the_present_and_takes_the_first_sequence(client):
    seen, record = recorder()
    sub = client.subscribe_resumable("/chat/**", record("a"))
    await __import__("asyncio").sleep(0)
    assert client.sent[-1]["options"] == {"resume": RESUME_FROM_PRESENT}
    assert sub.cursor() is None
    client._handle_message(logged(40, "/chat/a"))
    client._handle_message(logged(41, "/chat/b"))
    assert len(seen) == 2
    assert sub.cursor() == 41


async def test_the_catch_up_ack_moves_the_cursor_forward_only(client):
    seen, record = recorder()
    sub = client.subscribe_resumable("/chat/**", record("a"))
    client._handle_message(ack(sub.id, "/chat/**", 30))
    assert sub.cursor() == 30
    client._handle_message(ack(sub.id, "/chat/**", 20))
    client._handle_message(ack(sub.id, "/other/**", 50))
    client._handle_message(ack(sub.id + 1, "/chat/**", 50))
    assert sub.cursor() == 30
    client._handle_message(logged(30, "/chat/a"))
    assert seen == []


async def test_a_plain_subscription_gets_each_logged_event_once(client):
    seen, record = recorder()
    client.subscribe("/**", record("plain"))
    client.subscribe_resumable("/chat/**", record("live"))
    client._handle_message(logged(10, "/chat/a"))
    client._handle_message(logged(11, "/chat/b"))
    client.subscribe_resumable("/chat/**", record("replay"), after=0)
    for seq, address in [(10, "/chat/a"), (11, "/chat/b"), (12, "/chat/c")]:
        client._handle_message(logged(seq, address))
    assert [s for s in seen if s.startswith("plain ")] == ["plain /chat/a", "plain /chat/b", "plain /chat/c"]
    assert len([s for s in seen if s.startswith("live ")]) == 3
    assert len([s for s in seen if s.startswith("replay ")]) == 3


async def test_resubscribes_with_the_cursor_after_a_reconnect(client):
    seen, record = recorder()
    client.subscribe("/plain/**", record("p"))
    client.subscribe("/rated/**", record("r"), maxRate=10)
    known = client.subscribe_resumable("/chat/**", record("a"))
    client.subscribe_resumable("/alerts/**", record("b"))
    client._handle_message(logged(77, "/chat/x"))
    await __import__("asyncio").sleep(0)
    client.sent.clear()
    await client._resubscribe_all()
    assert [(m["pattern"], m["options"]) for m in client.sent] == [
        ("/plain/**", None),
        ("/rated/**", {"maxRate": 10}),
        ("/chat/**", {"resume": 77}),
        ("/alerts/**", {"resume": RESUME_FROM_PRESENT}),
    ]
    assert known.cursor() == 77


async def test_unsubscribe_forgets_the_cursor(client):
    seen, record = recorder()
    sub = client.subscribe_resumable("/chat/**", record("a"), after=3)
    sub.unsubscribe()
    client._handle_message(logged(4, "/chat/a"))
    assert seen == []
    assert sub.cursor() is None


# End to end against the relay binary, when it has been built
# (cargo build in deploy/relay). Set CLASP_RELAY_BIN to use another one.
import asyncio
import os
import socket
import subprocess
import tempfile
from pathlib import Path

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


async def _until(check, timeout=10.0):
    deadline = asyncio.get_running_loop().time() + timeout
    while asyncio.get_running_loop().time() < deadline:
        if check():
            return True
        await asyncio.sleep(0.02)
    return False


@pytest.mark.skipif(not RELAY_BIN.exists(), reason="relay binary not built")
async def test_a_saved_cursor_resumes_against_the_relay():
    port = _free_port()
    with tempfile.TemporaryDirectory() as cwd:
        relay = subprocess.Popen(
            [str(RELAY_BIN), "--host", "127.0.0.1", "--ws-port", str(port), "--replay-pattern", "/chat/**"],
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
            reader = Clasp(url, reconnect=False)
            writer = Clasp(url, reconnect=False)
            await reader.connect()
            await writer.connect()

            got = []
            sub = reader.subscribe_resumable("/chat/**", lambda v, a: got.append(a))
            assert await _until(lambda: sub.cursor() is not None), "catch-up ACK"
            await writer.emit("/chat/1", 1)
            assert await _until(lambda: got == ["/chat/1"])
            # Drop the connection under the client: it reconnects and
            # resubscribes with its cursor.
            reader.reconnect = True
            # Long enough that the next event is surely missed.
            reader.reconnect_interval = 0.5
            await reader._ws.close()
            assert await _until(lambda: not reader.connected)
            await writer.emit("/chat/x", 0)
            assert await _until(lambda: reader.connected)
            assert await _until(lambda: got == ["/chat/1", "/chat/x"]), got
            saved = sub.cursor()
            await reader.close()

            await writer.emit("/chat/2", 2)
            await writer.emit("/lights/1", 0)
            await writer.emit("/chat/3", 3)
            await asyncio.sleep(0.2)

            back = Clasp(url, reconnect=False)
            await back.connect()
            missed = []
            resumed = back.subscribe_resumable("/chat/**", lambda v, a: missed.append(a), after=saved)
            assert await _until(lambda: len(missed) == 2), missed
            assert await _until(lambda: resumed.cursor() == saved + 2)
            assert missed == ["/chat/2", "/chat/3"]
            await back.close()
            await writer.close()
        finally:
            relay.terminate()
            relay.wait(timeout=10)
