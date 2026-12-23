"""
CLASP Python client

Supports binary encoding for efficient wire format.
Backward compatible: can decode MessagePack frames (legacy).
"""

import asyncio
import inspect
import logging
import struct
import time
from typing import Any, Callable, Dict, List, Optional, Set, Union, Tuple
from dataclasses import dataclass, field

try:
    import websockets
    HAS_WEBSOCKETS = True
except ImportError:
    HAS_WEBSOCKETS = False

try:
    import msgpack
    HAS_MSGPACK = True
except ImportError:
    HAS_MSGPACK = False

from .timeline import timeline_value
from .fresh import kept_current
from .gets import ADDRESS_NOT_FOUND, PendingGets, decode_correlation, encode_correlation
from .errors import ClaspError, NotFoundError, RouterError, TokenRefusedError
from .same_value import _same_value
from .pattern import match_pattern
from .types import (
    Value,
    SignalType,
    QoS,
    PROTOCOL_VERSION,
    WS_SUBPROTOCOL,
    ServerInfo,
    SubscriptionCallback,
)

logger = logging.getLogger(__name__)


# Message type codes (binary format)
MSG_HELLO = 0x01
MSG_WELCOME = 0x02
MSG_ANNOUNCE = 0x03
MSG_SUBSCRIBE = 0x10
MSG_UNSUBSCRIBE = 0x11
MSG_PUBLISH = 0x20
MSG_SET = 0x21
MSG_GET = 0x22
MSG_SNAPSHOT = 0x23
MSG_LOGGED = 0x25
MSG_BUNDLE = 0x30
MSG_SYNC = 0x40
MSG_PING = 0x41
MSG_PONG = 0x42
MSG_ACK = 0x50
MSG_ERROR = 0x51
MSG_QUERY = 0x60
MSG_RESULT = 0x61

# The resume value that asks the router to start a resumable subscription
# from the present (the largest u64).
RESUME_FROM_PRESENT = 2**64 - 1

# ERROR codes that refuse the connection's token: Unauthorized, TokenExpired.
TOKEN_REFUSED = (300, 302)

# Longest wait between reconnect attempts, in seconds.
MAX_RECONNECT_DELAY = 30.0

# Value type codes (binary format)
VAL_NULL = 0x00
VAL_BOOL = 0x01
VAL_I8 = 0x02
VAL_I16 = 0x03
VAL_I32 = 0x04
VAL_I64 = 0x05
VAL_F32 = 0x06
VAL_F64 = 0x07
VAL_STRING = 0x08
VAL_BYTES = 0x09
VAL_ARRAY = 0x0A
VAL_MAP = 0x0B

# Signal type codes
SIG_PARAM = 0
SIG_EVENT = 1
SIG_STREAM = 2
SIG_GESTURE = 3
SIG_TIMELINE = 4


# The HELLO feature that asks the router for ERROR 201 on a GET miss.
NOT_FOUND_FEATURE = "notfound"
# The HELLO feature that asks the router for no ACK to a SET or BUNDLE that
# succeeds; this client never reads them.
NO_ACK_FEATURE = "noack"


class ResumableSubscription:
    """A subscription made with ``Clasp.subscribe_resumable``."""

    def __init__(self, sub_id: int, cursor: Callable[[], Optional[int]], unsubscribe: Callable[[], None]):
        self.id = sub_id
        self._cursor = cursor
        self.unsubscribe = unsubscribe

    def cursor(self) -> Optional[int]:
        """The log sequence of the last event delivered, or the position the
        router reported when the subscription caught up. None before either."""
        return self._cursor()


@dataclass
class ClaspBuilder:
    """Builder for CLASP client"""
    url: str
    name: str = "CLASP Python Client"
    features: List[str] = field(default_factory=lambda: ["param", "event", "stream"])
    token: Optional[str] = None
    reconnect: bool = True
    reconnect_interval: float = 5.0

    def with_name(self, name: str) -> "ClaspBuilder":
        """Set client name"""
        self.name = name
        return self

    def with_features(self, features: List[str]) -> "ClaspBuilder":
        """Set supported features"""
        self.features = features
        return self

    def with_token(self, token: str) -> "ClaspBuilder":
        """Set authentication token"""
        self.token = token
        return self

    def with_reconnect(self, enabled: bool, interval: float = 5.0) -> "ClaspBuilder":
        """Configure reconnection"""
        self.reconnect = enabled
        self.reconnect_interval = interval
        return self

    async def connect(self) -> "Clasp":
        """Build and connect"""
        client = Clasp(
            url=self.url,
            name=self.name,
            features=self.features,
            token=self.token,
            reconnect=self.reconnect,
            reconnect_interval=self.reconnect_interval,
        )
        await client.connect()
        return client


class Clasp:
    """
    CLASP client for Python

    Example:
        >>> sf = Clasp('ws://localhost:7330')
        >>> await sf.connect()
        >>>
        >>> @sf.on('/lumen/layer/*/opacity')
        >>> def handle_opacity(value, address):
        ...     print(f'{address} = {value}')
        >>>
        >>> await sf.set('/lumen/layer/0/opacity', 0.75)
    """

    def __init__(
        self,
        url: str,
        name: str = "CLASP Python Client",
        features: Optional[List[str]] = None,
        token: Optional[str] = None,
        reconnect: bool = True,
        reconnect_interval: float = 5.0,
        max_reconnect_attempts: int = 10,
    ):
        if not HAS_WEBSOCKETS:
            raise ImportError("websockets package required: pip install websockets")
        if not HAS_MSGPACK:
            raise ImportError("msgpack package required: pip install msgpack")

        self.url = url
        self.name = name
        self.features = features or ["param", "event", "stream"]
        self.token = token
        self.reconnect = reconnect
        self.reconnect_interval = reconnect_interval
        # Failed attempts in a row before giving up (0 = never give up).
        self.max_reconnect_attempts = max_reconnect_attempts

        self._ws: Optional[websockets.WebSocketClientProtocol] = None
        self._session_id: Optional[str] = None
        self._connected = False
        self._params: Dict[str, Value] = {}
        self._subscriptions: Dict[int, tuple] = {}  # id -> (pattern, callback)
        # For each cached param, its revision and when it arrived, on the
        # _arrivals count. A subscription's entry in _sub_since is that count
        # when it was made, so it has been given every param that arrived
        # after it.
        self._param_arrivals: Dict[str, tuple] = {}  # address -> (revision, order)
        self._arrivals = 0
        self._sub_since: Dict[int, int] = {}
        # Options of plain subscriptions, sent again after a reconnect.
        self._sub_options: Dict[int, Dict[str, Any]] = {}
        # Resumable subscriptions: id -> highest log sequence delivered, or
        # None while unknown.
        self._cursors: Dict[int, Optional[int]] = {}
        # Highest LOGGED sequence given to plain subscriptions.
        self._logged_high = 0
        # Ids for subscriptions and GETs, from one counter so that an
        # ERROR's correlation id names one request.
        self._next_id = 1
        self._server_time_offset = 0
        self._server: Optional[ServerInfo] = None
        self._gets = PendingGets()
        self._pending_queries: Dict[str, asyncio.Future] = {}
        self._receive_task: Optional[asyncio.Task] = None
        # Tasks running async callbacks and sends made from sync methods,
        # held so they are not collected before they finish.
        self._tasks: Set[asyncio.Task] = set()

        # Callbacks
        self._on_connect: List[Callable] = []
        self._on_disconnect: List[Callable] = []
        self._on_error: List[Callable] = []

    @classmethod
    def builder(cls, url: str) -> ClaspBuilder:
        """Create a builder"""
        return ClaspBuilder(url=url)

    @property
    def connected(self) -> bool:
        """Check if connected"""
        return self._connected

    @property
    def session_id(self) -> Optional[str]:
        """Get session ID"""
        return self._session_id

    @property
    def server(self) -> Optional[ServerInfo]:
        """What the router said about itself when the client last connected,
        or None before. ``features`` lists ``resume`` when it has an event log
        and ``getid`` when it answers each GET with its own reply. A reconnect
        may reach a router of another version."""
        return self._server

    def time(self) -> int:
        """Get current server time (microseconds)"""
        return int(time.time() * 1_000_000) + self._server_time_offset

    def _hello_features(self) -> List[str]:
        """The features HELLO lists: the configured ones plus `notfound`,
        which asks the router to answer a GET for an address with no value
        instead of leaving it to time out, and `noack`, which spares it an
        ACK per SET that nothing here reads. A router that does not know a
        feature ignores it."""
        features = list(self.features)
        for wanted in (NOT_FOUND_FEATURE, NO_ACK_FEATURE):
            if wanted not in features:
                features.append(wanted)
        return features

    async def connect(self) -> None:
        """Connect to server"""
        if self._connected:
            raise ClaspError("Already connected")

        try:
            self._ws = await websockets.connect(
                self.url,
                subprotocols=[WS_SUBPROTOCOL],
            )

            await self._send({
                "type": "HELLO",
                "version": PROTOCOL_VERSION,
                "name": self.name,
                "features": self._hello_features(),
                "token": self.token,
            })

            # Wait for WELCOME
            while True:
                data = await self._ws.recv()
                msg = self._decode(data)

                if msg.get("type") == "ERROR" and msg.get("code") in TOKEN_REFUSED:
                    raise TokenRefusedError(msg["code"], msg.get("message", ""))

                if msg.get("type") == "WELCOME":
                    self._welcomed(msg)
                    break

            await self._resubscribe_all()
            # GETs waiting across a reconnect: their replies were lost.
            for get in self._gets.requests():
                await self._send(get)

            # Start receive loop
            self._receive_task = asyncio.create_task(self._receive_loop())

        except Exception as e:
            # Do not stay marked connected without a receive loop.
            self._connected = False
            if self._ws is not None:
                try:
                    await self._ws.close()
                except Exception:
                    pass
            if isinstance(e, TokenRefusedError):
                raise
            raise ClaspError(f"Connection failed: {e}") from e

        self._call_each(self._on_connect)

    def _call_each(self, callbacks: List[Callable], *args: Any) -> None:
        """Run user callbacks. One that raises is logged and does not stop
        the others, the receive loop or a reconnect."""
        for cb in list(callbacks):
            try:
                result = cb(*args)
            except Exception:
                logger.exception("CLASP callback %r raised", cb)
                continue
            if inspect.isawaitable(result):
                self._spawn(result, lambda e, cb=cb: logger.error("CLASP callback %r raised", cb, exc_info=e))

    def _deliver(self, callback: Callable, value: Value, address: str) -> None:
        """Give a subscription callback a value. What it raises, at once or
        as an async callback, goes to on_error."""
        try:
            result = callback(value, address)
        except Exception as e:
            self._call_each(self._on_error, e)
            return
        if inspect.isawaitable(result):
            self._spawn(result, lambda e: self._call_each(self._on_error, e))

    def _spawn(self, awaitable: Any, failed: Callable[[BaseException], None]) -> None:
        """Run an async callback or a send as a task, held until it ends.
        What it raises goes to ``failed``."""
        task = asyncio.ensure_future(awaitable)
        self._tasks.add(task)

        def done(t: asyncio.Task) -> None:
            self._tasks.discard(t)
            if not t.cancelled() and t.exception() is not None:
                failed(t.exception())

        task.add_done_callback(done)

    def _send_soon(self, msg: Dict[str, Any]) -> None:
        """Send from a sync method, while connected. A message that cannot be
        sent now needs no retry: connect() sends every subscription again."""
        if self._connected:
            self._spawn(self._send(msg), lambda e: logger.debug("CLASP send failed: %s", e))

    def _subscribe_message(self, sub_id: int) -> Dict[str, Any]:
        pattern = self._subscriptions[sub_id][0]
        if sub_id in self._cursors:
            cursor = self._cursors[sub_id]
            options: Optional[Dict[str, Any]] = {
                "resume": RESUME_FROM_PRESENT if cursor is None else cursor
            }
        else:
            options = self._sub_options.get(sub_id)
        return {"type": "SUBSCRIBE", "id": sub_id, "pattern": pattern, "options": options}

    def _welcomed(self, msg: Dict[str, Any]) -> None:
        """Take in the router's WELCOME, on connecting and on each reconnect."""
        self._gets.welcome(msg.get("features", []))
        # Values held before a reconnect go to the callbacks once more, from
        # the first snapshot that holds them, as in 4.2: an app may have
        # cleared what it showed when the connection dropped. Later snapshots
        # on this connection repeat them only to newer subscriptions.
        self._param_arrivals.clear()
        self._server = ServerInfo(msg.get("name", ""), msg.get("version", 0), list(msg.get("features", [])))
        self._session_id = msg["session"]
        self._server_time_offset = msg["time"] - int(time.time() * 1_000_000)
        self._connected = True

    async def _resubscribe_all(self) -> None:
        """Send every subscription again after a reconnect; resumable ones
        carry their cursor, so the router replays what was missed. One that
        cannot be sent is reported and does not stop the others."""
        for sub_id in list(self._subscriptions):
            try:
                await self._send(self._subscribe_message(sub_id))
            except websockets.ConnectionClosed:
                raise
            except Exception as e:
                logger.warning("CLASP could not resubscribe %s: %s", self._subscriptions[sub_id][0], e)
                self._call_each(self._on_error, e)

    async def close(self) -> None:
        """Close connection"""
        self.reconnect = False
        self._connected = False

        if self._receive_task:
            self._receive_task.cancel()
            try:
                await self._receive_task
            except asyncio.CancelledError:
                pass

        if self._ws:
            await self._ws.close()
            self._ws = None

    def subscribe(
        self,
        pattern: str,
        callback: SubscriptionCallback,
        **options,
    ) -> Callable[[], None]:
        """
        Subscribe to address pattern

        Args:
            pattern: Address pattern (e.g., '/lumen/layer/*/opacity')
            callback: Function called with (value, address)
            **options: maxRate (or max_rate), epsilon, history

        Returns:
            Unsubscribe function
        """
        if "max_rate" in options:
            options.setdefault("maxRate", options.pop("max_rate"))
        sub_id = self._next_id
        self._next_id += 1

        self._subscriptions[sub_id] = (pattern, callback)
        self._sub_since[sub_id] = self._arrivals
        if options:
            self._sub_options[sub_id] = options

        self._send_soon({
            "type": "SUBSCRIBE",
            "id": sub_id,
            "pattern": pattern,
            "options": options if options else None,
        })

        def unsubscribe():
            self._sub_options.pop(sub_id, None)
            self._sub_since.pop(sub_id, None)
            if sub_id in self._subscriptions:
                del self._subscriptions[sub_id]
                self._send_soon({"type": "UNSUBSCRIBE", "id": sub_id})

        return unsubscribe

    def subscribe_resumable(
        self,
        pattern: str,
        callback: SubscriptionCallback,
        after: Optional[int] = None,
    ) -> "ResumableSubscription":
        """
        Subscribe with a replay cursor, for at-least-once delivery of the
        events the router logs (relays started with --replay-pattern).

        Events on logged addresses carry a log sequence. The subscription
        keeps the highest one as its cursor and drops any event at or below
        it. After a reconnect the client subscribes again with the cursor and
        the router sends the logged events that were missed. To resume in a
        later run, save ``cursor()`` and pass it as ``after``.

        Args:
            pattern: Address pattern
            callback: Function called with (value, address)
            after: None starts from now, 0 replays everything the router
                still holds, a saved cursor replays the events after it. If
                the router no longer holds events that old it sends ERROR 410
                and replays what it has.

        Returns:
            The subscription, with ``cursor()`` and ``unsubscribe()``.
        """
        sub_id = self._next_id
        self._next_id += 1
        self._subscriptions[sub_id] = (pattern, callback)
        self._sub_since[sub_id] = self._arrivals
        self._cursors[sub_id] = after
        self._send_soon({
            "type": "SUBSCRIBE",
            "id": sub_id,
            "pattern": pattern,
            "options": {"resume": RESUME_FROM_PRESENT if after is None else after},
        })

        def unsubscribe():
            self._cursors.pop(sub_id, None)
            self._sub_since.pop(sub_id, None)
            if sub_id in self._subscriptions:
                del self._subscriptions[sub_id]
                self._send_soon({"type": "UNSUBSCRIBE", "id": sub_id})

        return ResumableSubscription(sub_id, lambda: self._cursors.get(sub_id), unsubscribe)

    def on(self, pattern: str, **options) -> Callable[[SubscriptionCallback], SubscriptionCallback]:
        """
        Decorator for subscribing to address pattern

        Example:
            @sf.on('/lumen/layer/*/opacity')
            def handle_opacity(value, address):
                print(f'{address} = {value}')
        """
        def decorator(func: SubscriptionCallback) -> SubscriptionCallback:
            self.subscribe(pattern, func, **options)
            return func
        return decorator

    async def set(self, address: str, value: Value, *, ttl: Optional[int] = None, absolute: bool = False) -> None:
        """Set parameter value

        Args:
            address: Parameter address
            value: Value to set
            ttl: Per-message TTL in seconds (0 = never expire, None = server default)
            absolute: Sent as the absolute TTL flag. Both modes count from the last write; reads never extend a TTL
        """
        msg = {
            "type": "SET",
            "address": address,
            "value": value,
        }
        if ttl is not None:
            msg["ttl"] = ttl
            if absolute:
                msg["absolute"] = True
        await self._send(msg)

    async def get(self, address: str, timeout: float = 5.0) -> Value:
        """Get current value: from the cache while a subscription keeps it
        current, else from the router.

        Raises NotFoundError at once for an address with no value on a router
        that supports it (5.0 and later); an older router does not answer,
        and this raises ClaspError("Get timeout") after `timeout` seconds.

        A 5.0 router answers each GET with its own reply, so the value is at
        least as new as anything this client wrote before asking, and a GET
        it refuses (no read scope) raises RouterError at once. A GET still
        waiting when the connection drops is asked again after the reconnect.
        """
        # The cache only while a subscription keeps it current.
        if address in self._params and kept_current(self._subscriptions, self._sub_options, address):
            return self._params[address]

        get_id = self._next_id
        self._next_id += 1
        future = self._gets.open(get_id, address)
        try:
            await self._send(self._gets.request(get_id, address))
            return await asyncio.wait_for(future, timeout=timeout)
        except asyncio.TimeoutError:
            raise ClaspError("Get timeout")
        finally:
            self._gets.close(get_id)

    async def emit(self, address: str, payload: Value = None) -> None:
        """Emit event"""
        await self._send({
            "type": "PUBLISH",
            "address": address,
            "signal": "event",
            "payload": payload,
            "timestamp": self.time(),
        })

    async def stream(self, address: str, value: Value) -> None:
        """Send stream sample"""
        await self._send({
            "type": "PUBLISH",
            "address": address,
            "signal": "stream",
            "value": value,
            "timestamp": self.time(),
        })

    async def bundle(
        self,
        messages: List[Dict[str, Any]],
        at: Optional[int] = None,
    ) -> None:
        """Send several messages to be applied together.

        Args:
            messages: Each ``{"set": [address, value]}`` or
                ``{"emit": [address, payload]}``.
            at: Server time in microseconds (see ``time()``) to apply them
                at; None applies them at once.

        Raises:
            ValueError: An entry is neither form; nothing is sent.
        """
        formatted = []
        for m in messages:
            if not isinstance(m, dict) or not ("set" in m or "emit" in m):
                raise ValueError(
                    f"bundle entry {m!r} must be {{'set': [address, value]}} or {{'emit': [address, payload]}}"
                )
            if "set" in m:
                formatted.append({
                    "type": "SET",
                    "address": m["set"][0],
                    "value": m["set"][1],
                })
            elif "emit" in m:
                formatted.append({
                    "type": "PUBLISH",
                    "address": m["emit"][0],
                    "signal": "event",
                    "payload": m["emit"][1],
                })

        await self._send({
            "type": "BUNDLE",
            "timestamp": at,
            "messages": formatted,
        })

    async def query_signals(self, pattern: str, timeout: float = 5.0) -> List[Dict[str, Any]]:
        """
        Query available signals matching a pattern.

        Args:
            pattern: Address pattern (e.g., '/lumen/**')
            timeout: Timeout in seconds

        Returns:
            List of signal definitions with address, type, datatype, etc.
        """
        future = asyncio.get_running_loop().create_future()
        self._pending_queries[pattern] = future

        await self._send({
            "type": "QUERY",
            "pattern": pattern,
        })

        try:
            return await asyncio.wait_for(future, timeout=timeout)
        except asyncio.TimeoutError:
            if pattern in self._pending_queries:
                del self._pending_queries[pattern]
            raise ClaspError("Query timeout")

    async def get_signals(self, pattern: str, timeout: float = 5.0) -> List[Dict[str, Any]]:
        """Alias for query_signals"""
        return await self.query_signals(pattern, timeout)

    async def gesture(
        self,
        address: str,
        gesture_id: int,
        phase: str,
        payload: Optional[Value] = None,
    ) -> None:
        """
        Send gesture input (touch/pen/motion).

        Args:
            address: Signal address (e.g., '/input/touch/0')
            gesture_id: Unique identifier for this gesture stream
            phase: Phase of gesture ('start', 'move', 'end', 'cancel')
            payload: Gesture data (e.g., position, pressure)
        """
        await self._send({
            "type": "PUBLISH",
            "address": address,
            "signal": "gesture",
            "phase": phase,
            "id": gesture_id,
            "payload": payload,
            "timestamp": self.time(),
        })

    async def timeline(
        self,
        address: str,
        keyframes: List[Dict[str, Any]],
        loop: bool = False,
        start_time: Optional[int] = None,
        duration: Optional[int] = None,
    ) -> None:
        """
        Send timeline automation: keyframes with ``time`` in microseconds from
        the start, ``value``, and optionally ``easing`` and ``bezier``.
        Subscribers get the timeline as a map value, which
        ``clasp.timeline_from(value)`` reads back; the router does not play it.

        Example:
            await client.timeline('/lumen/layer/0/opacity', [
                {'time': 0, 'value': 0.0},
                {'time': 1000000, 'value': 1.0, 'easing': 'ease-out'},
            ], start_time=client.time() + 5_000_000)
        """
        await self._send({
            "type": "PUBLISH",
            "address": address,
            "signal": "timeline",
            "value": timeline_value(keyframes, loop, start_time, duration),
            "timestamp": start_time or self.time(),
        })

    def cached(self, address: str) -> Optional[Value]:
        """Get cached value"""
        return self._params.get(address)

    def on_connect(self, callback: Callable[[], None]) -> None:
        """Register connect callback"""
        self._on_connect.append(callback)

    def on_disconnect(self, callback: Callable[[Optional[str]], None]) -> None:
        """Register disconnect callback"""
        self._on_disconnect.append(callback)

    def on_error(self, callback: Callable[[Exception], None]) -> None:
        """Register error callback"""
        self._on_error.append(callback)

    def run(self) -> None:
        """Connect, then handle messages until the connection ends for good:
        close() from a callback, a drop with reconnect off, or a reconnect
        that gives up. Blocks; for scripts. Inside asyncio code, await
        connect() instead."""
        asyncio.run(self._run())

    async def _run(self) -> None:
        await self.connect()
        while True:
            task = self._receive_task
            if task is None:
                return
            try:
                await task
            except asyncio.CancelledError:
                return
            # A reconnect starts a new receive task before the old one ends.
            if self._receive_task is task:
                return

    # Private methods

    async def _send(self, msg: Dict[str, Any]) -> None:
        """Send message"""
        if not self._ws:
            raise ClaspError("Not connected")

        data = self._encode(msg)
        await self._ws.send(data)

    def _encode(self, msg: Dict[str, Any]) -> bytes:
        """Encode message to binary frame"""
        payload = self._encode_message_v3(msg)

        if len(payload) > 65535:
            raise ClaspError(f"Payload too large: {len(payload)} bytes (max 65535)")

        # Build frame header with encoding version bit
        flags = 0x01  # Encoding = 1 (binary), 0 = MessagePack (legacy)
        header = bytes([
            0x53,  # Magic
            flags,
            (len(payload) >> 8) & 0xFF,
            len(payload) & 0xFF,
        ])

        return header + payload

    def _decode(self, data: bytes) -> Dict[str, Any]:
        """Decode frame to message - auto-detects MessagePack vs binary encoding"""
        if len(data) < 4 or data[0] != 0x53:
            raise ClaspError("Invalid frame")

        flags = data[1]
        payload_len = (data[2] << 8) | data[3]
        has_timestamp = (flags & 0x20) != 0
        version = flags & 0x07

        offset = 12 if has_timestamp else 4
        payload = data[offset:offset + payload_len]

        # Check if v2 MessagePack (first byte is fixmap 0x80-0x8F or map)
        if len(payload) > 0:
            first = payload[0]
            if (first & 0xF0) == 0x80 or first in (0xDE, 0xDF):
                # v2 MessagePack
                return msgpack.unpackb(payload, raw=False)

        # Binary encoding format
        return self._decode_message_v3(payload)

    def _encode_message_v3(self, msg: Dict[str, Any]) -> bytes:
        """Encode message to binary format"""
        msg_type = msg.get("type")
        parts = []

        if msg_type == "SET":
            parts.append(struct.pack('B', MSG_SET))
            # Flags: [has_rev:1][lock:1][unlock:1][has_ttl:1][vtype:4]
            vtype = self._value_type(msg["value"])
            flags = vtype & 0x0F
            if msg.get("revision") is not None:
                flags |= 0x80
            if msg.get("lock"):
                flags |= 0x40
            if msg.get("unlock"):
                flags |= 0x20
            if msg.get("ttl") is not None:
                flags |= 0x10
            parts.append(struct.pack('B', flags))
            parts.append(self._encode_string(msg["address"]))
            parts.append(self._encode_value_data(msg["value"]))
            if msg.get("revision") is not None:
                parts.append(struct.pack('>Q', msg["revision"]))
            if msg.get("ttl") is not None:
                raw = msg["ttl"] & 0x7FFFFFFF
                if msg.get("absolute"):
                    raw |= 0x80000000
                parts.append(struct.pack('>I', raw))

        elif msg_type == "PUBLISH":
            parts.append(struct.pack('B', MSG_PUBLISH))
            sig_code = self._signal_type_code(msg.get("signal", "event"))
            phase_code = self._phase_code(msg.get("phase", "start"))
            flags = (sig_code & 0x07) << 5
            if msg.get("timestamp") is not None:
                flags |= 0x10
            if msg.get("id") is not None:
                flags |= 0x08
            flags |= phase_code & 0x07
            parts.append(struct.pack('B', flags))
            parts.append(self._encode_string(msg["address"]))

            if msg.get("value") is not None:
                parts.append(struct.pack('B', 1))
                parts.append(struct.pack('B', self._value_type(msg["value"])))
                parts.append(self._encode_value_data(msg["value"]))
            elif msg.get("payload") is not None:
                parts.append(struct.pack('B', 1))
                parts.append(struct.pack('B', self._value_type(msg["payload"])))
                parts.append(self._encode_value_data(msg["payload"]))
            else:
                parts.append(struct.pack('B', 0))

            if msg.get("timestamp") is not None:
                parts.append(struct.pack('>Q', msg["timestamp"]))
            if msg.get("id") is not None:
                parts.append(struct.pack('>I', msg["id"]))

        elif msg_type == "HELLO":
            parts.append(struct.pack('B', MSG_HELLO))
            parts.append(struct.pack('B', msg.get("version", PROTOCOL_VERSION)))
            features = 0
            for f in msg.get("features", []):
                if f == "param": features |= 0x80
                if f == "event": features |= 0x40
                if f == "stream": features |= 0x20
                if f == "gesture": features |= 0x10
                if f == "timeline": features |= 0x08
                if f == "noack": features |= 0x02
                if f == "notfound": features |= 0x01
            parts.append(struct.pack('B', features))
            parts.append(self._encode_string(msg.get("name", "")))
            parts.append(self._encode_string(msg.get("token") or ""))

        elif msg_type == "SUBSCRIBE":
            parts.append(struct.pack('B', MSG_SUBSCRIBE))
            parts.append(struct.pack('>I', msg["id"]))
            parts.append(self._encode_string(msg["pattern"]))
            type_mask = 0xFF
            types = msg.get("types", [])
            if types:
                type_mask = 0
                for t in types:
                    if t == "param": type_mask |= 0x01
                    if t == "event": type_mask |= 0x02
                    if t == "stream": type_mask |= 0x04
            parts.append(struct.pack('B', type_mask))
            opts = msg.get("options") or {}
            opt_flags = 0
            opt_parts = []
            if opts.get("maxRate") is not None:
                opt_flags |= 0x01
                opt_parts.append(struct.pack('>I', int(opts["maxRate"])))
            if opts.get("epsilon") is not None:
                opt_flags |= 0x02
                opt_parts.append(struct.pack('>d', opts["epsilon"]))
            if opts.get("history") is not None:
                opt_flags |= 0x04
                opt_parts.append(struct.pack('>I', int(opts["history"])))
            # Last, after any older option, so older decoders are unaffected.
            if opts.get("resume") is not None:
                opt_flags |= 0x10
                opt_parts.append(struct.pack('>Q', opts["resume"]))
            parts.append(struct.pack('B', opt_flags))
            parts.extend(opt_parts)

        elif msg_type == "UNSUBSCRIBE":
            parts.append(struct.pack('B', MSG_UNSUBSCRIBE))
            parts.append(struct.pack('>I', msg["id"]))

        elif msg_type == "GET":
            parts.append(struct.pack('B', MSG_GET))
            parts.append(self._encode_string(msg["address"]))
            parts.append(encode_correlation(msg.get("correlationId")))

        elif msg_type == "PING":
            parts.append(struct.pack('B', MSG_PING))

        elif msg_type == "PONG":
            parts.append(struct.pack('B', MSG_PONG))

        else:
            # Fall back to MessagePack for unsupported types
            return msgpack.packb(msg)

        return b''.join(parts)

    def _decode_message_v3(self, data: bytes) -> Dict[str, Any]:
        """Decode binary encoded message"""
        if not data:
            raise ClaspError("Empty message")

        msg_type = data[0]
        offset = 1

        if msg_type == MSG_SET:
            flags = data[offset]
            offset += 1
            vtype = flags & 0x0F
            has_rev = (flags & 0x80) != 0
            lock = (flags & 0x40) != 0
            unlock = (flags & 0x20) != 0
            has_ttl = (flags & 0x10) != 0

            address, offset = self._decode_string(data, offset)
            value, offset = self._decode_value_data(data, offset, vtype)
            revision = None
            if has_rev:
                revision = struct.unpack_from('>Q', data, offset)[0]
                offset += 8
            ttl = None
            absolute = False
            if has_ttl:
                raw = struct.unpack_from('>I', data, offset)[0]
                offset += 4
                if raw == 0:
                    ttl = 0
                else:
                    ttl = raw & 0x7FFFFFFF
                    absolute = bool(raw & 0x80000000)

            return {
                "type": "SET",
                "address": address,
                "value": value,
                "revision": revision,
                "lock": lock,
                "unlock": unlock,
                "ttl": ttl,
                "absolute": absolute,
            }

        elif msg_type == MSG_PUBLISH:
            return self._decode_publish_body(data, offset)

        elif msg_type == MSG_LOGGED:
            seq = struct.unpack_from('>Q', data, offset)[0]
            return {
                "type": "LOGGED",
                "seq": seq,
                "publish": self._decode_publish_body(data, offset + 8),
            }

        elif msg_type == MSG_ACK:
            flags = data[offset]
            offset += 1
            ack: Dict[str, Any] = {"type": "ACK"}
            if flags & 0x01:
                ack["address"], offset = self._decode_string(data, offset)
            if flags & 0x02:
                ack["revision"] = struct.unpack_from('>Q', data, offset)[0]
                offset += 8
            if flags & 0x04:
                ack["locked"] = data[offset] != 0
                offset += 1
            if flags & 0x08:
                ack["holder"], offset = self._decode_string(data, offset)
            if flags & 0x10:
                ack["correlationId"] = struct.unpack_from('>I', data, offset)[0]
                offset += 4
            return ack

        elif msg_type == MSG_WELCOME:
            version = data[offset]
            offset += 1
            feature_flags = data[offset]
            offset += 1
            features = []
            if feature_flags & 0x80: features.append("param")
            if feature_flags & 0x40: features.append("event")
            if feature_flags & 0x20: features.append("stream")
            if feature_flags & 0x10: features.append("gesture")
            if feature_flags & 0x08: features.append("timeline")
            if feature_flags & 0x02: features.append("resume")
            if feature_flags & 0x01: features.append("getid")

            time_val = struct.unpack_from('>Q', data, offset)[0]
            offset += 8
            session, offset = self._decode_string(data, offset)
            name, offset = self._decode_string(data, offset)
            token, offset = self._decode_string(data, offset)

            return {
                "type": "WELCOME",
                "version": version,
                "session": session,
                "name": name,
                "features": features,
                "time": time_val,
                "token": token if token else None,
            }

        elif msg_type == MSG_SNAPSHOT:
            count = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            params = []
            for _ in range(count):
                address, offset = self._decode_string(data, offset)
                vtype = data[offset]
                offset += 1
                value, offset = self._decode_value_data(data, offset, vtype)
                revision = struct.unpack_from('>Q', data, offset)[0]
                offset += 8
                opt_flags = data[offset]
                offset += 1
                writer = None
                timestamp = None
                if opt_flags & 0x01:
                    writer, offset = self._decode_string(data, offset)
                if opt_flags & 0x02:
                    timestamp = struct.unpack_from('>Q', data, offset)[0]
                    offset += 8
                params.append({
                    "address": address,
                    "value": value,
                    "revision": revision,
                    "writer": writer,
                    "timestamp": timestamp,
                })

            snapshot = {"type": "SNAPSHOT", "params": params}
            if (get_id := decode_correlation(data, offset)) is not None:
                snapshot["correlationId"] = get_id
            return snapshot

        elif msg_type == MSG_PING:
            return {"type": "PING"}

        elif msg_type == MSG_PONG:
            return {"type": "PONG"}

        elif msg_type == MSG_ERROR:
            code = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            message, offset = self._decode_string(data, offset)
            flags = data[offset]
            offset += 1
            address = None
            if flags & 0x01:
                address, offset = self._decode_string(data, offset)
            error = {"type": "ERROR", "code": code, "message": message, "address": address}
            if flags & 0x02:
                error["correlationId"] = struct.unpack_from('>I', data, offset)[0]
            return error

        elif msg_type == MSG_RESULT:
            # RESULT format: signal_count(2) + signals...
            count = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            signals = []
            for _ in range(count):
                address, offset = self._decode_string(data, offset)
                sig_type = data[offset]
                offset += 1
                datatype = None
                access = None
                # Decode optional fields if present
                opt_flags = data[offset] if offset < len(data) else 0
                offset += 1
                if opt_flags & 0x01:
                    datatype, offset = self._decode_string(data, offset)
                if opt_flags & 0x02:
                    access, offset = self._decode_string(data, offset)
                signals.append({
                    "address": address,
                    "type": self._signal_type_from_code(sig_type),
                    "datatype": datatype,
                    "access": access,
                })
            return {"type": "RESULT", "signals": signals}

        elif msg_type == MSG_QUERY:
            pattern, offset = self._decode_string(data, offset)
            return {"type": "QUERY", "pattern": pattern}

        else:
            raise ClaspError(f"Unknown message type: 0x{msg_type:02x}")

    def _decode_publish_body(self, data: bytes, offset: int) -> Dict[str, Any]:
        """A PUBLISH without its type byte, as PUBLISH and LOGGED carry it."""
        flags = data[offset]
        offset += 1
        sig_code = (flags >> 5) & 0x07
        has_ts = (flags & 0x10) != 0
        has_id = (flags & 0x08) != 0
        phase_code = flags & 0x07

        address, offset = self._decode_string(data, offset)
        value_indicator = data[offset]
        offset += 1
        value = None
        if value_indicator == 1:
            vtype = data[offset]
            offset += 1
            value, offset = self._decode_value_data(data, offset, vtype)

        timestamp = None
        if has_ts:
            timestamp = struct.unpack_from('>Q', data, offset)[0]
            offset += 8

        gesture_id = None
        if has_id:
            gesture_id = struct.unpack_from('>I', data, offset)[0]
            offset += 4

        return {
            "type": "PUBLISH",
            "address": address,
            "signal": self._signal_type_from_code(sig_code),
            "value": value,
            "timestamp": timestamp,
            "id": gesture_id,
            "phase": self._phase_from_code(phase_code),
        }

    def _encode_string(self, s: str) -> bytes:
        """Encode string with length prefix"""
        encoded = s.encode('utf-8')
        return struct.pack('>H', len(encoded)) + encoded

    def _decode_string(self, data: bytes, offset: int) -> Tuple[str, int]:
        """Decode length-prefixed string"""
        length = struct.unpack_from('>H', data, offset)[0]
        offset += 2
        s = data[offset:offset + length].decode('utf-8')
        return s, offset + length

    def _encode_value_data(self, value: Value) -> bytes:
        """Encode value data (without type code)"""
        if value is None:
            return b''
        if isinstance(value, bool):
            return struct.pack('B', 1 if value else 0)
        if isinstance(value, int):
            return struct.pack('>q', value)
        if isinstance(value, float):
            return struct.pack('>d', value)
        if isinstance(value, str):
            return self._encode_string(value)
        if isinstance(value, bytes):
            return struct.pack('>H', len(value)) + value
        if isinstance(value, list):
            parts = [struct.pack('>H', len(value))]
            for item in value:
                parts.append(struct.pack('B', self._value_type(item)))
                parts.append(self._encode_value_data(item))
            return b''.join(parts)
        if isinstance(value, dict):
            parts = [struct.pack('>H', len(value))]
            for k, v in value.items():
                parts.append(self._encode_string(k))
                parts.append(struct.pack('B', self._value_type(v)))
                parts.append(self._encode_value_data(v))
            return b''.join(parts)
        return b''

    def _decode_value_data(self, data: bytes, offset: int, vtype: int) -> Tuple[Value, int]:
        """Decode value data based on type code"""
        if vtype == VAL_NULL:
            return None, offset
        if vtype == VAL_BOOL:
            return data[offset] != 0, offset + 1
        if vtype == VAL_I8:
            return struct.unpack_from('b', data, offset)[0], offset + 1
        if vtype == VAL_I16:
            return struct.unpack_from('>h', data, offset)[0], offset + 2
        if vtype == VAL_I32:
            return struct.unpack_from('>i', data, offset)[0], offset + 4
        if vtype == VAL_I64:
            return struct.unpack_from('>q', data, offset)[0], offset + 8
        if vtype == VAL_F32:
            return struct.unpack_from('>f', data, offset)[0], offset + 4
        if vtype == VAL_F64:
            return struct.unpack_from('>d', data, offset)[0], offset + 8
        if vtype == VAL_STRING:
            return self._decode_string(data, offset)
        if vtype == VAL_BYTES:
            length = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            return data[offset:offset + length], offset + length
        if vtype == VAL_ARRAY:
            count = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            arr = []
            for _ in range(count):
                item_type = data[offset]
                offset += 1
                item, offset = self._decode_value_data(data, offset, item_type)
                arr.append(item)
            return arr, offset
        if vtype == VAL_MAP:
            count = struct.unpack_from('>H', data, offset)[0]
            offset += 2
            m = {}
            for _ in range(count):
                key, offset = self._decode_string(data, offset)
                val_type = data[offset]
                offset += 1
                val, offset = self._decode_value_data(data, offset, val_type)
                m[key] = val
            return m, offset
        return None, offset

    def _value_type(self, value: Value) -> int:
        """Get value type code"""
        if value is None:
            return VAL_NULL
        if isinstance(value, bool):
            return VAL_BOOL
        if isinstance(value, int):
            return VAL_I64
        if isinstance(value, float):
            return VAL_F64
        if isinstance(value, str):
            return VAL_STRING
        if isinstance(value, bytes):
            return VAL_BYTES
        if isinstance(value, list):
            return VAL_ARRAY
        if isinstance(value, dict):
            return VAL_MAP
        return VAL_NULL

    def _signal_type_code(self, sig: str) -> int:
        """Get signal type code"""
        return {
            "param": SIG_PARAM,
            "event": SIG_EVENT,
            "stream": SIG_STREAM,
            "gesture": SIG_GESTURE,
            "timeline": SIG_TIMELINE,
        }.get(sig, SIG_EVENT)

    def _signal_type_from_code(self, code: int) -> str:
        """Get signal type from code"""
        return {
            SIG_PARAM: "param",
            SIG_EVENT: "event",
            SIG_STREAM: "stream",
            SIG_GESTURE: "gesture",
            SIG_TIMELINE: "timeline",
        }.get(code, "event")

    def _phase_code(self, phase: str) -> int:
        """Get gesture phase code"""
        return {"start": 0, "move": 1, "end": 2, "cancel": 3}.get(phase, 0)

    def _phase_from_code(self, code: int) -> str:
        """Get gesture phase from code"""
        return {0: "start", 1: "move", 2: "end", 3: "cancel"}.get(code, "start")

    async def _receive_loop(self) -> None:
        """Receive message loop"""
        try:
            while self._connected and self._ws:
                data = await self._ws.recv()
                try:
                    msg = self._decode(data)
                    self._handle_message(msg)
                except Exception as e:
                    # One frame that cannot be read does not end the connection.
                    self._call_each(self._on_error, e)
            return

        except asyncio.CancelledError:
            raise

        except websockets.ConnectionClosed as e:
            reason = str(e)

        except Exception as e:
            self._call_each(self._on_error, e)
            reason = str(e)

        self._connected = False
        self._call_each(self._on_disconnect, reason)

        if self.reconnect:
            await self._reconnect()

    async def _reconnect(self) -> None:
        """Connect again after the connection dropped. Before each attempt it
        waits reconnect_interval times 1.5 to the power of the attempts made,
        at most 30 s. It stops once connected, on close(), when the router
        refuses the token, or after max_reconnect_attempts failures in a row;
        the last two are reported to on_error."""
        attempts = 0
        while self.reconnect:
            if self.max_reconnect_attempts and attempts >= self.max_reconnect_attempts:
                self._call_each(
                    self._on_error,
                    ClaspError(f"Max reconnect attempts ({self.max_reconnect_attempts}) reached"),
                )
                return
            await asyncio.sleep(
                min(self.reconnect_interval * 1.5 ** min(attempts, 20), MAX_RECONNECT_DELAY)
            )
            if not self.reconnect:
                return
            attempts += 1
            try:
                await self.connect()
                return
            except TokenRefusedError as e:
                self._call_each(self._on_error, e)
                return
            except Exception:
                pass

    def _handle_message(self, msg: Dict[str, Any]) -> None:
        """Handle incoming message"""
        msg_type = msg.get("type")

        if msg_type == "SET":
            address = msg["address"]
            value = msg["value"]
            self._cache_param(address, value, msg.get("revision"))
            self._notify_subscribers(address, value)

        elif msg_type == "SNAPSHOT":
            for param in msg.get("params", []):
                address = param["address"]
                value = param["value"]
                # A snapshot repeats what the client may already hold: the
                # one after WELCOME and the one each SUBSCRIBE gets both hold
                # values older subscriptions were given. Those go only to
                # subscriptions made since the value arrived.
                held = self._param_arrivals.get(address)
                unchanged = (
                    held is not None
                    and held[0] == param.get("revision")
                    and address in self._params
                    and _same_value(self._params[address], value)
                )
                # After the notifications below, every subscription has it.
                self._cache_param(address, value, param.get("revision"))
                self._notify_subscribers(address, value, held[1] if unchanged else None)
            self._gets.snapshot(msg)

        elif msg_type == "PUBLISH":
            address = msg["address"]
            value = msg["value"] if msg.get("value") is not None else msg.get("payload")
            self._notify_subscribers(address, value)

        elif msg_type == "LOGGED":
            seq = msg["seq"]
            publish = msg["publish"]
            address = publish["address"]
            value = publish.get("value")
            new_to_plain = seq > self._logged_high
            for sub_id, (pattern, callback) in list(self._subscriptions.items()):
                if not self._match_pattern(pattern, address):
                    continue
                if sub_id in self._cursors:
                    cursor = self._cursors[sub_id]
                    deliver = cursor is None or seq > cursor
                    if deliver:
                        self._cursors[sub_id] = seq
                else:
                    deliver = new_to_plain
                if deliver:
                    self._deliver(callback, value, address)
            self._logged_high = max(self._logged_high, seq)

        elif msg_type == "ACK":
            # The ACK that ends a resumable subscription's catch-up carries
            # the log position it has reached.
            sub_id = msg.get("correlationId")
            position = msg.get("revision")
            if sub_id in self._cursors and position is not None:
                pattern = self._subscriptions[sub_id][0]
                cursor = self._cursors[sub_id]
                if msg.get("address") == pattern and (cursor is None or position > cursor):
                    self._cursors[sub_id] = position

        elif msg_type == "PING":
            self._send_soon({"type": "PONG"})

        elif msg_type == "RESULT":
            # Handle signal query results
            signals = msg.get("signals", [])
            # Try to match with pending queries
            for pattern, future in list(self._pending_queries.items()):
                if not future.done():
                    future.set_result(signals)
                    del self._pending_queries[pattern]
                    break

        elif msg_type == "ERROR":
            # A router that knows the `notfound` feature answers a GET for an
            # address with no value with ERROR 201. It is the reply to that
            # GET, not a failure, so it fails only that GET and is not printed.
            # A refused GET fails at once, on a router that echoes GET ids.
            address = msg.get("address")
            error = RouterError(msg.get("code", 0), msg.get("message", ""), address)
            self._gets.error(msg, lambda a: NotFoundError(f"No value at {a}"), lambda _: error)
            if msg.get("code") == ADDRESS_NOT_FOUND:
                return
            if self._on_error:
                self._call_each(self._on_error, error)
            else:
                logger.warning("%s", error)

    def _cache_param(self, address: str, value: Value, revision: Optional[int]) -> None:
        self._params[address] = value
        self._arrivals += 1
        self._param_arrivals[address] = (revision, self._arrivals)

    def _notify_subscribers(
        self, address: str, value: Value, arrived_at: Optional[int] = None
    ) -> None:
        """Notify matching subscribers. With ``arrived_at``, the arrival order
        of a value the client already held, only subscriptions made since then
        are notified."""
        for sub_id, (pattern, callback) in list(self._subscriptions.items()):
            if arrived_at is not None and self._sub_since.get(sub_id, 0) < arrived_at:
                continue
            if self._match_pattern(pattern, address):
                self._deliver(callback, value, address)

    def _match_pattern(self, pattern: str, address: str) -> bool:
        """Whether ``address`` matches ``pattern``; see :func:`match_pattern`."""
        return match_pattern(pattern, address)
