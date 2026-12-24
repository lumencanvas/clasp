"""A timeline as a CLASP value, the form it takes on the wire.

The value of a Timeline PUBLISH is a map::

    {
        "keyframes": [{"time", "value", "easing", "bezier"?}, ...],
        "loop": bool,
        "start_time": int,   # optional, router clock in microseconds
        "duration": int,     # optional, microseconds
    }

``time`` is microseconds from the start. Subscribers get that map as the
value; ``timeline_from(value)`` reads it.
"""

from typing import Any, Dict, Iterable, Optional

EASINGS = ("linear", "ease-in", "ease-out", "ease-in-out", "step", "cubic-bezier")


def timeline_value(
    keyframes: Iterable[Dict[str, Any]],
    loop: bool = False,
    start_time: Optional[int] = None,
    duration: Optional[int] = None,
) -> Dict[str, Any]:
    """The map a Timeline PUBLISH carries for these keyframes."""
    frames = []
    for k in keyframes:
        frame = {"time": int(k["time"]), "value": k["value"], "easing": k.get("easing") or "linear"}
        if k.get("bezier") is not None:
            frame["bezier"] = [float(p) for p in k["bezier"]]
        frames.append(frame)
    value: Dict[str, Any] = {"keyframes": frames, "loop": bool(loop)}
    if start_time is not None:
        value["start_time"] = int(start_time)
    if duration is not None:
        value["duration"] = int(duration)
    return value


def _micros(value: Any) -> Optional[int]:
    """Microseconds from an int, or a whole float (JavaScript sends floats)."""
    if isinstance(value, bool):
        return None
    if isinstance(value, int) and value >= 0:
        return value
    if isinstance(value, float) and value >= 0 and value.is_integer():
        return int(value)
    return None


def timeline_from(value: Any) -> Optional[Dict[str, Any]]:
    """The timeline a Timeline PUBLISH's value describes, in the form
    ``timeline_value`` returns, or None if it is not one (not a map, no
    keyframes, a keyframe without time and value, an unknown easing)."""
    if not isinstance(value, dict) or not isinstance(value.get("keyframes"), list):
        return None
    frames = []
    for k in value["keyframes"]:
        if not isinstance(k, dict) or "value" not in k:
            return None
        time = _micros(k.get("time"))
        easing = k.get("easing") or "linear"
        if time is None or easing not in EASINGS:
            return None
        frame = {"time": time, "value": k["value"], "easing": easing}
        bezier = k.get("bezier")
        if bezier is not None:
            if not isinstance(bezier, list) or len(bezier) != 4:
                return None
            if not all(isinstance(p, (int, float)) and not isinstance(p, bool) for p in bezier):
                return None
            frame["bezier"] = [float(p) for p in bezier]
        frames.append(frame)
    loop = value.get("loop", False)
    if loop is None:
        loop = False
    if not isinstance(loop, bool):
        return None
    timeline: Dict[str, Any] = {"keyframes": frames, "loop": loop}
    for key in ("start_time", "duration"):
        if value.get(key) is not None:
            micros = _micros(value[key])
            if micros is None:
                return None
            timeline[key] = micros
    return timeline
