"""
CLASP Bundles & Scheduling Example (Python)

Demonstrates atomic bundles and scheduled execution.

Usage:
    python bundles_and_scheduling.py
"""

import asyncio
import os
from datetime import datetime

from clasp import Clasp

CLASP_URL = os.environ.get("CLASP_URL", "ws://localhost:7330")


async def main():
    print("=== CLASP Bundles & Scheduling Example (Python) ===\n")

    client = Clasp(CLASP_URL, name="Bundle Demo")
    await client.connect()
    print("Connected to CLASP server")

    # Print every change, with the local time it arrived.
    @client.on("/show/**")
    def on_change(value, address):
        time_str = datetime.now().strftime("%H:%M:%S.%f")[:-3]
        print(f"[{time_str}] {address} = {value}")

    await asyncio.sleep(0.1)

    # =====================
    # 1. Atomic Bundle
    # =====================
    print("\n--- 1. Atomic Bundle ---")
    print("Setting multiple values atomically...")

    await client.bundle(
        [
            {"set": ["/show/scene/active", "sunset"]},
            {"set": ["/show/lights/1/brightness", 0.8]},
            {"set": ["/show/lights/1/color", {"r": 255, "g": 180, "b": 100}]},
            {"set": ["/show/lights/2/brightness", 0.6]},
            {"emit": ["/show/scene/activated", {"name": "sunset"}]},
        ]
    )
    print("Atomic bundle sent!")

    await asyncio.sleep(0.5)

    # =====================
    # 2. Scheduled Bundle
    # =====================
    print("\n--- 2. Scheduled Bundle ---")

    execute_at = client.time() + 2_000_000  # server time, 2 seconds from now
    print("Scheduling bundle for 2 seconds from now...")

    await client.bundle(
        [
            {"set": ["/show/scheduled/counter", 1]},
            {"emit": ["/show/scheduled/triggered", {"scheduled": True}]},
        ],
        at=execute_at,
    )

    print("Scheduled bundle sent! Waiting for execution...")
    await asyncio.sleep(2.5)

    # =====================
    # 3. Chained Animation
    # =====================
    print("\n--- 3. Chained Scheduled Bundles (Animation) ---")
    print("Creating a 5-step fade animation...")

    animation_start = client.time() + 500_000
    step_duration = 200_000

    for i in range(6):
        await client.bundle(
            [
                {"set": ["/show/animation/brightness", i / 5]},
                {"set": ["/show/animation/step", i]},
            ],
            at=animation_start + i * step_duration,
        )

    print("Animation scheduled! Watching...")
    await asyncio.sleep(2.0)

    # =====================
    # 4. Mixed Bundle
    # =====================
    print("\n--- 4. Mixed Bundle with Events and Params ---")

    await client.bundle(
        [
            {"set": ["/show/cue/current", "intro"]},
            {"set": ["/show/cue/progress", 0]},
            {"emit": ["/show/cue/started", {"name": "intro"}]},
        ]
    )
    print("Mixed bundle sent!")

    await asyncio.sleep(0.5)

    await client.close()
    print("\n=== Bundle demos complete ===")


if __name__ == "__main__":
    asyncio.run(main())
