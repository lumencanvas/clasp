"""Which cached values are current.

The router sends a change only to the subscriptions it matches, so a value
cached any other way (the snapshot after WELCOME, the reply to an earlier
GET) can be out of date.
"""

from typing import Any, Dict, Mapping

from .pattern import match_pattern


def kept_current(
    subscriptions: Mapping[int, tuple],
    options: Mapping[int, Dict[str, Any]],
    address: str,
) -> bool:
    """Whether a subscription keeps the cached value of `address` current:
    one matches it and asks for every change. The router applies the
    loosest limits of a connection's matching subscriptions, so one without
    `epsilon` is enough; `maxRate` only delays the last value."""
    for sub_id, entry in subscriptions.items():
        if (options.get(sub_id) or {}).get("epsilon") is None and match_pattern(entry[0], address):
            return True
    return False
