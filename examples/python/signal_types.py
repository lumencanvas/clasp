"""
CLASP Signal Types Example (Python)

Demonstrates the five signal types. One client sends and another listens:
a router does not send a client its own events, streams, gestures or
timelines (it does send its own param changes to a matching subscription).

- Param: Stateful values
- Event: One-shot triggers
- Stream: High-frequency data
- Gesture: Phased input
- Timeline: Automation

Usage:
    python signal_types.py
"""

import asyncio
import math
import os

from clasp import Clasp, timeline_from

CLASP_URL = os.environ.get("CLASP_URL", "ws://localhost:7330")


async def main():
    print("=== CLASP Signal Types Example (Python) ===\n")

    client = Clasp(CLASP_URL, name="Signal Types Sender")
    listener = Clasp(CLASP_URL, name="Signal Types Listener")
    await client.connect()
    await listener.connect()
    print("Connected to CLASP server")

    # =====================
    # 1. PARAM
    # =====================
    print("\n--- 1. PARAM (Stateful Values) ---")

    @listener.on("/mixer/**")
    def on_mixer(value, address):
        print(f"[PARAM] {address} = {value}")

    await asyncio.sleep(0.1)

    await client.set("/mixer/master/volume", 0.8)
    await client.set("/mixer/master/mute", False)
    await client.set("/mixer/channel/1/volume", 0.65)

    await asyncio.sleep(0.3)

    # The subscription keeps the listener's cached value current.
    print(f"\nCached master volume: {listener.cached('/mixer/master/volume')}")

    # =====================
    # 2. EVENT
    # =====================
    print("\n--- 2. EVENT (One-Shot Triggers) ---")

    @listener.on("/cue/**")
    def on_cue(payload, address):
        print(f"[EVENT] {address}: {payload}")

    await asyncio.sleep(0.1)

    await client.emit("/cue/go", {"cue_id": "intro", "fade_time": 2.0})
    await client.emit("/cue/stop", {"immediate": False})

    await asyncio.sleep(0.3)

    # =====================
    # 3. STREAM
    # =====================
    print("\n--- 3. STREAM (High-Frequency Data) ---")

    stream_count = [0]

    # At most 30 updates a second for each address.
    @listener.on("/sensor/**", max_rate=30)
    def on_sensor(value, address):
        stream_count[0] += 1
        if stream_count[0] % 10 == 0:
            print(f"[STREAM] {address} = {value} (received {stream_count[0]})")

    await asyncio.sleep(0.1)

    print("Streaming 60 values at 60 Hz...")
    for i in range(60):
        t = i / 60
        await client.stream(
            "/sensor/accelerometer",
            {"x": math.sin(t * math.pi * 2), "y": math.cos(t * math.pi * 2), "z": 0.98},
        )
        await asyncio.sleep(0.016)

    await asyncio.sleep(0.3)
    print(f"Sent 60 stream values, received {stream_count[0]}")

    # =====================
    # 4. GESTURE
    # =====================
    print("\n--- 4. GESTURE (Phased Input) ---")

    @listener.on("/input/**")
    def on_gesture(payload, address):
        print(f"[GESTURE] {address} at ({payload['x']}, {payload['y']})")

    await asyncio.sleep(0.1)

    gesture_id = 1
    await client.gesture("/input/mouse", gesture_id, "start", {"x": 100, "y": 100})
    for i in range(1, 6):
        await client.gesture("/input/mouse", gesture_id, "move", {"x": 100 + i * 20, "y": 100 + i * 10})
        await asyncio.sleep(0.05)
    await client.gesture("/input/mouse", gesture_id, "end", {"x": 200, "y": 150})

    await asyncio.sleep(0.3)

    # =====================
    # 5. TIMELINE
    # =====================
    print("\n--- 5. TIMELINE (Automation) ---")

    # A timeline arrives as a dict value; the subscriber plays it.
    @listener.on("/automation/**")
    def on_timeline(value, address):
        timeline = timeline_from(value)
        if timeline:
            frames = timeline["keyframes"]
            print(f"[TIMELINE] {address}: {len(frames)} keyframes over "
                  f"{frames[-1]['time']} us, loop={timeline['loop']}")
        else:
            print(f"[TIMELINE] {address}: {value}")

    await asyncio.sleep(0.1)

    # Keyframe times are microseconds from the start.
    await client.timeline(
        "/automation/light/brightness",
        [
            {"time": 0, "value": 0.0, "easing": "linear"},
            {"time": 1_000_000, "value": 1.0, "easing": "ease-out"},
            {"time": 3_000_000, "value": 1.0, "easing": "linear"},
            {"time": 5_000_000, "value": 0.0, "easing": "ease-in"},
        ],
        loop=True,
    )

    await asyncio.sleep(0.3)

    print("\n=== Signal Type Summary ===")
    print("| Type     | QoS     | Persists | Use Case                    |")
    print("|----------|---------|----------|-----------------------------|")
    print("| Param    | Confirm | Yes      | Faders, settings, state     |")
    print("| Event    | Confirm | No       | Button press, cue trigger   |")
    print("| Stream   | Fire    | No       | Sensors, meters (30-60Hz)   |")
    print("| Gesture  | Fire    | No       | Touch, pen, mouse drag      |")
    print("| Timeline | Commit  | No       | Animation, automation       |")

    await client.close()
    await listener.close()
    print("\n=== Signal types demo complete ===")


if __name__ == "__main__":
    asyncio.run(main())
