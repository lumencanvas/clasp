"""GET: one address's current value, asked of the router.

The reply is a one-entry SNAPSHOT, the message the router also sends after
WELCOME and after each SUBSCRIBE, and those can hold a value older than one
this client has written since. A router whose WELCOME lists ``getid`` (5.0
and later) echoes the id each GET carries, so a GET ends only with its own
reply. An older router gets GETs without an id, and a GET ends with the next
snapshot entry for its address, as in 4.5.
"""

import asyncio
import struct
from typing import Any, Callable, Dict, List, Optional, Tuple

#: The WELCOME feature by which a router says it echoes GET ids.
GET_ID_FEATURE = "getid"
#: ERROR code for an address with no value.
ADDRESS_NOT_FOUND = 201


def encode_correlation(correlation_id: Optional[int]) -> bytes:
    """The ``[flags:u8][id:u32]`` that may end a GET or SNAPSHOT: nothing
    without an id, so such a message is encoded as 4.5 encodes it."""
    if correlation_id is None:
        return b""
    return struct.pack(">BI", 0x01, correlation_id)


def decode_correlation(data: bytes, offset: int) -> Optional[int]:
    """The id after a GET or SNAPSHOT at ``offset``, if there is one."""
    if offset >= len(data) or not data[offset] & 0x01:
        return None
    return struct.unpack_from(">I", data, offset + 1)[0]


class PendingGets:
    """The GETs waiting for their reply, by id."""

    def __init__(self) -> None:
        self._waiting: Dict[int, Tuple[str, asyncio.Future]] = {}
        # Whether the router echoes GET ids: its WELCOME listed `getid`.
        self._correlated = False

    def welcome(self, features: List[str]) -> None:
        """Take note of a connection's WELCOME; a reconnect may reach a
        router of another version."""
        self._correlated = GET_ID_FEATURE in features

    def open(self, get_id: int, address: str) -> asyncio.Future:
        future = asyncio.get_running_loop().create_future()
        self._waiting[get_id] = (address, future)
        return future

    def close(self, get_id: int) -> None:
        self._waiting.pop(get_id, None)

    def request(self, get_id: int, address: str) -> Dict[str, Any]:
        """The GET to send for waiting GET ``get_id``: with the id only to a
        router that echoes it."""
        msg: Dict[str, Any] = {"type": "GET", "address": address}
        if self._correlated:
            msg["correlationId"] = get_id
        return msg

    def requests(self) -> List[Dict[str, Any]]:
        """The GETs still waiting, to ask again on a new connection."""
        return [self.request(get_id, address) for get_id, (address, _) in self._waiting.items()]

    def snapshot(self, msg: Dict[str, Any]) -> None:
        """End the GETs a SNAPSHOT answers."""
        params = msg.get("params", [])
        get_id = msg.get("correlationId")
        if get_id is not None:
            waiting = self._waiting.pop(get_id, None)
            if waiting is not None:
                address, future = waiting
                values = [p["value"] for p in params if p["address"] == address]
                _settle(future, lambda f: f.set_result(values[0] if values else None))
        elif not self._correlated:
            for param in params:
                for future in self._take_all(param["address"]):
                    _settle(future, lambda f: f.set_result(param["value"]))

    def error(self, msg: Dict[str, Any], miss: Callable[[str], Exception],
              refused: Callable[[Dict[str, Any]], Exception]) -> None:
        """End the GET an ERROR answers: ERROR 201 (no value), which fails it
        with ``miss(address)``, or a refusal carrying the GET's id, which
        fails it with ``refused(msg)``. A router that does not echo ids sends
        ERROR 201 with the GET's address only."""
        not_found = msg.get("code") == ADDRESS_NOT_FOUND
        if self._correlated:
            get_id = msg.get("correlationId")
            waiting = None if get_id is None else self._waiting.pop(get_id, None)
            ended = [] if waiting is None else [waiting]
        elif not_found and msg.get("address") is not None:
            ended = [(msg["address"], f) for f in self._take_all(msg["address"])]
        else:
            ended = []
        for address, future in ended:
            error = miss(address) if not_found else refused(msg)
            _settle(future, lambda f: f.set_exception(error))

    def _take_all(self, address: str) -> List[asyncio.Future]:
        ids = [get_id for get_id, (a, _) in self._waiting.items() if a == address]
        return [self._waiting.pop(get_id)[1] for get_id in ids]


def _settle(future: asyncio.Future, end: Callable[[asyncio.Future], None]) -> None:
    # A GET that timed out has its future cancelled.
    if not future.done():
        end(future)
