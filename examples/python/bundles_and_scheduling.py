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
    @client.on("/**")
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
            {"set": ["/scene/active", "sunset"]},
            {"set": ["/lights/1/brightness", 0.8]},
            {"set": ["/lights/1/color", {"r": 255, "g": 180, "b": 100}]},
            {"set": ["/lights/2/brightness", 0.6]},
            {"emit": ["/scene/activated", {"name": "sunset"}]},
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
            {"set": ["/scheduled/counter", 1]},
            {"emit": ["/scheduled/triggered", {"scheduled": True}]},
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
                {"set": ["/animation/brightness", i / 5]},
                {"set": ["/animation/step", i]},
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
            {"set": ["/cue/current", "intro"]},
            {"set": ["/cue/progress", 0]},
            {"emit": ["/cue/started", {"name": "intro"}]},
        ]
    )
    print("Mixed bundle sent!")

    await asyncio.sleep(0.5)

    await client.close()
    print("\n=== Bundle demos complete ===")


if __name__ == "__main__":
    asyncio.run(main())
