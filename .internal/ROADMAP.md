# CLASP Roadmap

Updated 2026-12-04. One list of what is left, in the order it is planned. Detail lives in the linked files; this file says what and in which order.

## Where things stand

- **v4.5.0** is released (24 crates, npm SDK, Docker image).
- **Branch `relay-scaling`** (not merged, not pushed, no PR) carries the 6-phase scaling plan in `SCALING-PLAN.md`. Phases 0 to 4 are built. Phase 5 items done: token expiry and revocation recheck, MQTT auth, NATS permissions, cluster-wide signed login, capability-token hardening with signal-type scopes, and event replay (JetStream QoS, design in `QOS-REPLAY-DESIGN.md`). Both Phase 5 gates pass.

## 1. Finish the scaling branch

Small fixes found along the way, each with a test:

1. Codec allocation amplification: decoders call `with_capacity(count)` with a count read off the wire before reading the elements.
2. `crates/clasp-router/tests/adapter_tests.rs` does not compile (blocks `clippy --all-targets --features full`); `osc-server` alone does not compile without `mqtt-server`.
3. `DEFRA.md` and `docs/defra/state-store.md` still describe the old standalone state store and flags that do not exist.
4. Stale poll-sync paragraph in `SCALING-PLAN.md`.

Needs a decision before building:

5. GET on an address with no value sends no reply, so the client waits out its 5 s timeout. Options: reply with an empty SNAPSHOT, or an ERROR 201 `AddressNotFound`. Wire-visible.
6. Session resume token (HELLO carries a token, a reconnect keeps its session id). Event replay already covers missed events; this would cover identity (P2P peers, presence). Wire change.

Larger follow-ups, can ship after the branch merges:

7. Cross-pod late-joiner state for in-memory clusters (today a pod's snapshot holds only what its own clients were subscribed to).
8. Rules engine, MQTT and OSC adapters across pods (pod-local today).
9. Per-pod cap on distinct bus subjects.
10. Delivery-time scope recheck (Phase 5 item c): only needed if scopes ever change within a session; today a scope change closes the session.

## 2. Bridge: all the protocols (needed by the other project's 1.14)

The Bridge app has forms for sACN and DMX, but the `clasp-service` binary it bundles is built with default features (osc, midi, artnet, mqtt, websocket, http). sACN, DMX, Socket.IO and lens exist only behind its `full` feature, and the release workflow never turns that on.

Turning on `full` is not enough for DMX: in `crates/clasp-bridge/src/dmx.rs` the ENTTEC DMX USB Pro and Open DMX / FTDI outputs are stubs that log "not yet implemented, using virtual mode" and send nothing. sACN is implemented.

1. Implement USB DMX output in `clasp-bridge` behind the `dmx` feature: ENTTEC Pro framing (0x7E, label 6, length, start code plus 512 slots, 0xE7) and Open DMX / FTDI (250000 baud 8N2, break and mark-after-break before each frame). Test the framing without hardware (byte-level unit tests, and a pty for the serial path); verify on a real interface before release.
2. Port listing that finds the interfaces on macOS, Linux and Windows (today it scans `/dev` names only and returns nothing on Windows).
3. Build `clasp-service` with sACN and DMX (and Socket.IO if it builds on all four release targets) in `release.yml` and in the Bridge app's packaging. Check the Linux build dependencies the serial crate brings (libudev).
4. Have `clasp-service` report which protocols it was built with, and have the Bridge app hide or disable the ones it lacks, so a build without a protocol cannot offer it.
5. Docs: bridge protocol pages for sACN and USB DMX, and the supported interfaces.
6. Ship it in the next CLASP release (below).

## 3. Release

Needs an explicit go-ahead: PR of `relay-scaling` to `main`, then a release (crates, npm `@clasp-to/core`, Python, Docker, Bridge app). Release notes are listed in the project handoff (behavior changes from Phases 0 to 5, the replay wire additions, the Python reconnect fix). Also:

- A Docker image that can carry the cluster crates (today it builds against crates.io 4.5).
- DO marketplace deploy button uses a private snapshot ID.
