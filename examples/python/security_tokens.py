"""
CLASP Security & Tokens Example (Python)

Demonstrates authentication and authorization with CPSK tokens and scopes.

Usage:
    # A tokens file: one token per line, then its scopes
    cat > tokens.txt <<'TOKENS'
    cpsk_read_only_demo_token read:/**
    cpsk_lights_control_demo_token read:/**,write:/lights/**
    cpsk_admin_demo_token admin:/**
    TOKENS

    # Start a router that requires tokens
    cargo run -p clasp-router-server -- --listen 127.0.0.1:7330 \\
        --auth-mode authenticated --token-file tokens.txt

    python security_tokens.py

A write the token does not allow is refused with ERROR 301. set() does not
wait for an answer, so the refusal arrives at on_error.
"""

import asyncio
import os

from clasp import Clasp, TokenRefusedError

CLASP_URL = os.environ.get("CLASP_URL", "ws://localhost:7330")

TOKENS = {
    "read_only": os.environ.get("READ_TOKEN", "cpsk_read_only_demo_token"),
    "lights_control": os.environ.get("LIGHTS_TOKEN", "cpsk_lights_control_demo_token"),
    "admin": os.environ.get("ADMIN_TOKEN", "cpsk_admin_demo_token"),
}


async def connect_with(token, name):
    """Connect with ``token``; refusals of later writes are printed."""
    client = Clasp(CLASP_URL, name=name, token=token, reconnect=False)
    client.on_error(lambda e: print(f"  refused: {e}"))
    await client.connect()
    return client


async def demonstrate_read_only():
    print("\n=== Read-Only Token Demo ===")
    print("Scope: read:/**")

    client = await connect_with(TOKENS["read_only"], "Read-Only Client")
    print("Connected with read-only token")

    @client.on("/lights/**")
    def on_lights(value, address):
        print(f"  [READ] {address} = {value}")

    print("Subscribed to /lights/** (allowed)")

    print("Writing /lights/1/brightness (not allowed):")
    await client.set("/lights/1/brightness", 0.5)
    await asyncio.sleep(0.3)

    await client.close()


async def demonstrate_scoped_write():
    print("\n=== Scoped Write Token Demo ===")
    print("Scope: read:/**,write:/lights/**")

    client = await connect_with(TOKENS["lights_control"], "Lights Controller")
    print("Connected with lights control token")

    await client.set("/lights/living-room/brightness", 0.75)
    print("Set /lights/living-room/brightness = 0.75 (allowed)")

    print("Writing /audio/master/volume (not allowed):")
    await client.set("/audio/master/volume", 0.8)
    await asyncio.sleep(0.3)

    await client.close()


async def demonstrate_admin():
    print("\n=== Admin Token Demo ===")
    print("Scope: admin:/**")

    client = await connect_with(TOKENS["admin"], "Admin Client")
    print("Connected with admin token")

    await client.set("/lights/1/brightness", 1.0)
    await client.set("/audio/master/volume", 0.7)
    await client.set("/system/config/debug", True)
    await asyncio.sleep(0.3)
    print("Admin writes to all namespaces (allowed)")

    await client.close()


async def main():
    print("=== CLASP Security & Tokens Example (Python) ===")
    print(f"Server: {CLASP_URL}")

    # Without a token: an open router lets us in, an authenticated one refuses.
    probe = Clasp(CLASP_URL, name="Probe", reconnect=False)
    try:
        await probe.connect()
    except TokenRefusedError:
        print("\nThe router requires a token: running the demos")
    else:
        print("\nThe router is in open mode (no token needed); start it with --auth-mode authenticated")
        await probe.close()
        return

    try:
        await demonstrate_read_only()
        await demonstrate_scoped_write()
        await demonstrate_admin()
    except TokenRefusedError as e:
        print(f"\nA demo token was refused ({e}); is the router using tokens.txt from above?")
        return

    print("\n=== All security demos complete ===")


if __name__ == "__main__":
    asyncio.run(main())
