"""Whether a value the client already holds is the one a snapshot repeats."""

from typing import Any


def _same_value(a: Any, b: Any) -> bool:
    """Whether two values are the same: of the same type and equal, element
    by element in lists and maps, so that ``1``, ``1.0`` and ``True`` differ
    at any depth. NaN is the same as NaN, as the JS client has it."""
    if type(a) is not type(b):
        return False
    if isinstance(a, float):
        return a == b or (a != a and b != b)
    if isinstance(a, (list, tuple)):
        return len(a) == len(b) and all(_same_value(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(_same_value(a[k], b[k]) for k in a)
    return a == b
