"""Cross-version check of addresses without the leading slash, as Python
apps written for 3.x and 4.x send them.

python py_legacy.py <ws url> <label>
"""
import asyncio
import json
import sys
import time

from clasp import Clasp

URL, LABEL = sys.argv[1], sys.argv[2]
NS = f"pylegacy{''.join(c for c in LABEL if c.isalnum())}{int(time.time()) % 100000}"
results = []


def check(name, ok, detail=""):
    results.append({"name": name, "ok": bool(ok), "detail": str(detail)})


async def main():
    writer = Clasp(URL)
    await writer.connect()
    reader = Clasp(URL)
    await reader.connect()
    got = []
    reader.subscribe(f"{NS}/**", lambda value, address, *rest: got.append((address, value)))
    await asyncio.sleep(0.3)
    await writer.set(f"{NS}/x", 5)
    await writer.emit(f"{NS}/go", "now")
    await asyncio.sleep(0.5)
    check("bare subscriber gets a bare set", (f"{NS}/x", 5) in got, got)
    check("bare subscriber gets a bare event", any(a == f"{NS}/go" for a, _ in got), got)
    try:
        value = await asyncio.wait_for(reader.get(f"{NS}/x"), 6)
        check("bare get by another client", value == 5, value)
    except Exception as e:  # noqa: BLE001
        check("bare get by another client", False, repr(e))
    await writer.close()
    await reader.close()


try:
    asyncio.run(asyncio.wait_for(main(), 30))
except Exception as e:  # noqa: BLE001
    check("run", False, repr(e))
print(json.dumps({"label": LABEL, "url": URL, "results": results}))
