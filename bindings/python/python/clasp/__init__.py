"""
CLASP - Creative Low-Latency Application Streaming Protocol

A modern protocol for creative tools communication, bridging OSC, MIDI, DMX,
Art-Net and more with a unified, stateful interface.

Example:
    >>> import asyncio
    >>> from clasp import Clasp
    >>>
    >>> async def main():
    ...     sf = Clasp('ws://localhost:7330')
    ...     await sf.connect()
    ...
    ...     @sf.on('/lumen/layer/*/opacity')
    ...     def on_opacity(value, address):
    ...         print(f'{address} = {value}')
    ...
    ...     await sf.set('/lumen/layer/0/opacity', 0.75)
    ...     await asyncio.Event().wait()  # keep running
    >>>
    >>> asyncio.run(main())
"""

__version__ = "4.3.0"
__author__ = "LumenCanvas"

from .client import (
    Clasp,
    ClaspBuilder,
    ClaspError,
    NotFoundError,
    ResumableSubscription,
    RouterError,
    TokenRefusedError,
    RESUME_FROM_PRESENT,
)
from .timeline import timeline_from, timeline_value
from .types import (
    ServerInfo,
    Value,
    SignalType,
    QoS,
    Message,
    PROTOCOL_VERSION,
    DEFAULT_WS_PORT,
    DEFAULT_DISCOVERY_PORT,
)

__all__ = [
    "Clasp",
    "ClaspBuilder",
    "ClaspError",
    "NotFoundError",
    "RouterError",
    "TokenRefusedError",
    "ResumableSubscription",
    "RESUME_FROM_PRESENT",
    "timeline_from",
    "timeline_value",
    "ServerInfo",
    "Value",
    "SignalType",
    "QoS",
    "Message",
    "PROTOCOL_VERSION",
    "DEFAULT_WS_PORT",
    "DEFAULT_DISCOVERY_PORT",
]
