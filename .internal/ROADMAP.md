# CLASP Roadmap

Updated 2026-12-04. One list of what is left, in the order it is planned. Detail lives in the linked files; this file says what and in which order.

## Where things stand

- **v4.5.0** is released (24 crates, npm SDK, Docker image).
- **Branch `relay-scaling`** (not merged, not pushed, no PR) carries the 6-phase scaling plan in `SCALING-PLAN.md`. Phases 0 to 4 are built. Phase 5 items done: token expiry and revocation recheck, MQTT auth, NATS permissions, cluster-wide signed login, capability-token hardening with signal-type scopes, and event replay (JetStream QoS, design in `QOS-REPLAY-DESIGN.md`). Both Phase 5 gates pass.

## 1. Finish the scaling branch

Small fixes found along the way, each with a test:

1. DONE 7258ac0: codec allocation amplification (a 3 byte frame reserved 8 MB).
2. DONE f222ac5: `adapter_tests.rs` compiles and runs in CI; each adapter feature builds alone.
3. DONE fde41b6: `DEFRA.md` and `docs/defra/state-store.md` describe the state store as built.
4. DONE fde41b6: stale poll-sync paragraph in `SCALING-PLAN.md`.

Needs a decision before building:

5. GET on an address with no value sends no reply, so the client waits out its 5 s timeout. Options: reply with an empty SNAPSHOT, or an ERROR 201 `AddressNotFound`. Wire-visible.
6. Session resume token (HELLO carries a token, a reconnect keeps its session id). Event replay already covers missed events; this would cover identity (P2P peers, presence). Wire change.

Larger follow-ups, can ship after the branch merges:

7. DONE 4acbd97, f677792: `clasp bridge -b PROTOCOL` runs any of the nine bridges against a router (it was a stub); protocol pages, CLI reference, docs-site configurator and the SDK's BridgeCommand now describe and generate the real command. Found and fixed on the way: MIDI output ignored the addresses input writes, HTTP GET used a different address than PUT, the Bridge app dropped MQTT credentials.
8. Cross-pod late-joiner state for in-memory clusters (today a pod's snapshot holds only what its own clients were subscribed to).
9. Rules engine, MQTT and OSC adapters across pods (pod-local today).
10. Per-pod cap on distinct bus subjects.
11. Delivery-time scope recheck (Phase 5 item c): only needed if scopes ever change within a session; today a scope change closes the session.

## 2. Bridge: all the protocols (needed by the other project's 1.14)

The Bridge app has forms for sACN and DMX, but the `clasp-service` binary it bundles is built with default features (osc, midi, artnet, mqtt, websocket, http). sACN, DMX, Socket.IO and lens exist only behind its `full` feature, and the release workflow never turns that on.

Turning on `full` is not enough for DMX: in `crates/clasp-bridge/src/dmx.rs` the ENTTEC DMX USB Pro and Open DMX / FTDI outputs are stubs that log "not yet implemented, using virtual mode" and send nothing. sACN is implemented.

Built 2026-12-04 (5634ac6, cb89776):

1. DONE USB DMX output in `clasp-bridge` (`dmx` feature): ENTTEC Pro Send DMX messages and raw Open DMX / FTDI framing with break and mark-after-break, reopen after unplug, serialport-based port listing on all platforms (no libudev needed). Tested with byte-level tests and a pty.
2. DONE `clasp-service` defaults include sACN, DMX and Socket.IO, so `release.yml` and the Bridge app packaging (both run a plain `cargo build -p clasp-service`) carry them. Lens stays opt-in.
3. DONE the service reports its protocols in `ready`; the app greys out and refuses the others.
4. DONE DMX docs page rewritten.

Left:

5. Hardware check before release, on an ENTTEC DMX USB Pro and an Open DMX / FTDI cable: fixtures respond, the Open DMX break is long enough (the serial break mapping cannot be tested on a pty), unplug and replug recovers. Windows: port listing and 250000 baud on the FTDI driver.
6. A CI run of the release workflow's build matrix (macOS x64/arm64, Linux, Windows) to confirm sACN, serialport and Socket.IO build on every target.
7. Ship it in the next CLASP release (below).

## 3. Release

Needs an explicit go-ahead: PR of `relay-scaling` to `main`, then a release (crates, npm `@clasp-to/core`, Python, Docker, Bridge app). Release notes are listed in the project handoff (behavior changes from Phases 0 to 5, the replay wire additions, the Python reconnect fix). Also:

- A Docker image that can carry the cluster crates (today it builds against crates.io 4.5).
- A Docker image with the `clasp` CLI: the SDK's `BridgeCommand.toDockerCompose()` defaults to an image named `clasp-cli`, which is not published.
- DO marketplace deploy button uses a private snapshot ID.
