"""Snapshots repeat values the client already holds: the one after WELCOME
and the one each SUBSCRIBE gets. A subscription is given each value once."""

import pytest

from clasp import Clasp


@pytest.fixture
async def client():
    c = Clasp("ws://unused")

    async def send(msg):
        pass

    c._send = send
    return c


def recorder():
    seen = []
    return seen, (lambda tag: (lambda value, address: seen.append(f"{tag} {address}={value!r}")))


def snapshot(*params):
    return {"type": "SNAPSHOT", "params": [
        {"address": a, "value": v, "revision": r} for a, v, r in params
    ]}


def set_msg(address, value, revision):
    return {"type": "SET", "address": address, "value": value, "revision": revision}


async def test_a_subscription_made_before_the_connect_snapshot_gets_each_value_once(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    assert seen == ["a /a/x=1"]


async def test_a_new_subscription_gets_values_an_older_one_already_had(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(set_msg("/a/x", 1, 3))
    client.subscribe("/a/x", record("b"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    assert seen == ["a /a/x=1", "b /a/x=1"]


async def test_a_value_is_not_repeated_to_a_new_subscription_given_it(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client.subscribe("/a/x", record("b"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client.subscribe("/a/*", record("c"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    assert seen == ["a /a/x=1", "b /a/x=1", "c /a/x=1"]


async def test_held_values_repeat_once_after_the_welcome_of_a_reconnect(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client.subscribe("/a/x", record("b"))
    welcome = {"type": "WELCOME", "session": "s", "name": "r", "version": 1, "features": [], "time": 0}
    client._welcomed(welcome)
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    assert seen == ["a /a/x=1", "b /a/x=1"]
    client._welcomed(welcome)
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    assert seen == ["a /a/x=1", "b /a/x=1", "a /a/x=1", "b /a/x=1"]


async def test_a_new_revision_goes_to_everyone(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(snapshot(("/a/x", 1, 3)))
    client._handle_message(snapshot(("/a/x", 2, 4)))
    # The same value written again, perhaps while the client was away.
    client._handle_message(snapshot(("/a/x", 2, 5)))
    assert seen == ["a /a/x=1", "a /a/x=2", "a /a/x=2"]


async def test_a_different_value_at_the_same_revision_goes_to_everyone(client):
    # A router that restarted counts revisions from the start again.
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(snapshot(("/a/x", 1, 1)))
    client._handle_message(snapshot(("/a/x", True, 1)))
    client._handle_message(snapshot(("/a/x", 5, 1)))
    assert seen == ["a /a/x=1", "a /a/x=True", "a /a/x=5"]
    assert client.cached("/a/x") == 5


async def test_maps_lists_and_bytes_compare_by_content(client):
    seen, record = recorder()
    client.subscribe("/a/**", record("a"))
    client._handle_message(snapshot(("/a/0", {"k": [1, "two"]}, 1), ("/a/1", b"\x01\x02", 1)))
    client._handle_message(snapshot(("/a/0", {"k": [1, "two"]}, 1), ("/a/1", b"\x01\x02", 1)))
    assert len(seen) == 2
    client._handle_message(snapshot(("/a/0", {"k": [1, "three"]}, 1), ("/a/1", b"\x01\x03", 1)))
    assert len(seen) == 4


async def test_an_unsubscribed_subscription_is_forgotten(client):
    seen, record = recorder()
    unsubscribe = client.subscribe("/a/**", record("a"))
    unsubscribe()
    assert client._sub_since == {}


def test_values_compare_by_type_at_every_depth():
    from clasp.same_value import _same_value

    assert not _same_value([1], [1.0])
    assert not _same_value({"k": 1}, {"k": True})
    assert not _same_value([1, 2], [1])
    assert _same_value([1, {"k": [2.5, b"x"]}], [1, {"k": [2.5, b"x"]}])
    assert _same_value(float("nan"), float("nan"))
    assert not _same_value(1.0, float("nan"))
