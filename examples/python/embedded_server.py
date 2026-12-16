#!/usr/bin/env python3
"""
Example: CLASP in Your Python Application

There is no Python router: this application connects to a CLASP router
(clasp-relay or clasp-router) as a client. It:
1. Publishes data from its own logic
2. Subscribes to commands from other clients

Usage:
    # Start a router first
    cargo run -p clasp-router-server -- --listen 127.0.0.1:7330

    # Then run this script (Ctrl+C to stop)
    python examples/python/embedded_server.py
"""

import asyncio
import os
import random
import time

from clasp import Clasp

CLASP_URL = os.environ.get("CLASP_URL", "ws://localhost:7330")


async def main():
    print("Python application with CLASP integration")

    client = Clasp(CLASP_URL, name="Python App")
    await client.connect()
    print("Connected to CLASP router")

    # Commands from other clients
    @client.on("/commands/**")
    def on_command(value, address):
        print(f"Received command: {address} = {value}")
        if address == "/commands/reset":
            print("Resetting sensors...")

    start_time = time.time()

    print("\nPublishing sensor data every second...")
    print("Press Ctrl+C to stop\n")

    try:
        while True:
            cpu_usage = random.uniform(0.2, 0.8)
            memory_usage = random.uniform(0.4, 0.7)
            temperature = random.uniform(20, 35)
            uptime = int(time.time() - start_time)

            await client.set("/system/cpu", cpu_usage)
            await client.set("/system/memory", memory_usage)
            await client.set("/sensors/temperature", temperature)
            await client.set("/system/uptime", uptime)

            print(
                f"Published: cpu={cpu_usage * 100:.1f}%, "
                f"mem={memory_usage * 100:.1f}%, "
                f"temp={temperature:.1f} C, "
                f"uptime={uptime}s"
            )

            await asyncio.sleep(1)
    finally:
        await client.close()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        print("\nShutting down")
