"""Cross-version check: one CLASP Python client build against one router.

python py_compat.py <ws url> <label>
"""
import asyncio
import json
import sys
import time

from clasp import Clasp

URL, LABEL = sys.argv[1], sys.argv[2]
NS = f"/compat/{LABEL}"
results = []


def check(name, ok, detail=""):
    results.append({"name": name, "ok": bool(ok), "detail": str(detail)})


async def connect(name):
    client = Clasp(URL, name=name)
    await client.connect()
    return client


async def main():
    a = await connect("a")
    b = await connect("b")
    seen = {}
    b.subscribe(f"{NS}/**", lambda value, address, *rest: seen.setdefault(address, []).append(value))
    await asyncio.sleep(0.3)

    await a.set(f"{NS}/p", 1)
    await a.set(f"{NS}/p", 2)
    await a.set(f"{NS}/obj", {"r": 255, "list": [1, 2.5, "x"]})
    await a.emit(f"{NS}/e", {"k": 1})
    await a.stream(f"{NS}/s", 0.5)
    await a.gesture(f"{NS}/g", 7, "start", {"x": 0})
    await a.gesture(f"{NS}/g", 7, "end", {"x": 2})
    await a.bundle([{"set": [f"{NS}/b1", 1]}, {"set": [f"{NS}/b2", 2]}])
    await asyncio.sleep(1.0)

    last = lambda k: (seen.get(f"{NS}/{k}") or [None])[-1]
    check("set delivered, last value wins", last("p") == 2, seen.get(f"{NS}/p"))
    check("map value", last("obj") == {"r": 255, "list": [1, 2.5, "x"]}, last("obj"))
    check("event delivered", f"{NS}/e" in seen, seen.get(f"{NS}/e"))
    check("stream delivered", f"{NS}/s" in seen)
    check("gesture delivered", f"{NS}/g" in seen, seen.get(f"{NS}/g"))
    check("bundle sets delivered", last("b1") == 1 and last("b2") == 2)
    check("trailing ** does not match the parent", NS not in seen)

    try:
        check("get by the writer", await a.get(f"{NS}/p") == 2)
    except Exception as e:  # noqa: BLE001
        check("get by the writer", False, repr(e))
    fresh = await connect("fresh")
    try:
        check("get by another client", await fresh.get(f"{NS}/obj") == {"r": 255, "list": [1, 2.5, "x"]})
    except Exception as e:  # noqa: BLE001
        check("get by another client", False, repr(e))

    t0 = time.monotonic()
    try:
        outcome = await asyncio.wait_for(fresh.get(f"{NS}/missing"), 8)
    except asyncio.TimeoutError:
        outcome = "hung"
    except Exception as e:  # noqa: BLE001
        outcome = f"raised {type(e).__name__}: {e}"
    check("get of a missing address ends", outcome != "hung", f"{outcome} after {int((time.monotonic() - t0) * 1000)} ms")

    late = await connect("late")
    late_seen = {}
    late.subscribe(f"{NS}/**", lambda value, address, *rest: late_seen.__setitem__(address, value))
    await asyncio.sleep(0.7)
    check("late joiner gets current values", late_seen.get(f"{NS}/p") == 2 and late_seen.get(f"{NS}/b2") == 2, late_seen)
    check("late joiner gets no events", f"{NS}/e" not in late_seen)

    for c in (a, b, fresh, late):
        await c.close()


try:
    asyncio.run(asyncio.wait_for(main(), 60))
except Exception as e:  # noqa: BLE001
    check("run", False, repr(e))
print(json.dumps({"label": LABEL, "url": URL, "results": results}))
