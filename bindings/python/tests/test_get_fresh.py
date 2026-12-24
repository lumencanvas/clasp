"""GET and the cache.

The router sends changes only to subscribers, so a value cached without a
subscription (from the snapshot after WELCOME, or an earlier GET) may be out
of date: GET asks the router for it.
"""

import asyncio

import pytest

from clasp import Clasp


@pytest.fixture
async def client():
    c = Clasp("ws://unused")
    c.sent = []

    async def send(msg):
        c.sent.append(msg)

    c._send = send
    c._connected = True
    return c


def snapshot(client, address, value, revision):
    client._handle_message(
        {"type": "SNAPSHOT", "params": [{"address": address, "value": value, "revision": revision}]}
    )


def gets(client):
    return [m for m in client.sent if m.get("type") == "GET"]


async def test_asks_the_router_for_a_value_no_subscription_keeps_current(client):
    snapshot(client, "/x", 1, 1)  # the snapshot after WELCOME
    pending = asyncio.ensure_future(client.get("/x"))
    await asyncio.sleep(0)
    assert len(gets(client)) == 1
    snapshot(client, "/x", 2, 2)  # the reply
    assert await asyncio.wait_for(pending, 1.0) == 2


async def test_answers_from_the_cache_while_a_subscription_keeps_it_current(client):
    client.subscribe("/x", lambda v, a: None)
    await asyncio.sleep(0)
    snapshot(client, "/x", 1, 1)
    assert await asyncio.wait_for(client.get("/x"), 1.0) == 1
    assert gets(client) == []


async def test_asks_the_router_when_the_only_subscription_skips_small_changes(client):
    client.subscribe("/x", lambda v, a: None, epsilon=0.5)
    await asyncio.sleep(0)
    snapshot(client, "/x", 1, 1)
    pending = asyncio.ensure_future(client.get("/x"))
    await asyncio.sleep(0)
    assert len(gets(client)) == 1
    snapshot(client, "/x", 1.1, 2)
    assert await asyncio.wait_for(pending, 1.0) == 1.1
