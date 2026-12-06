# CLASP Roadmap

Updated 2026-12-05. One list of what is left, in the order it is planned. Detail lives in the linked files; this file says what and in which order.

## Where things stand

- **v4.5.0** is released (24 crates, npm SDK, Docker image).
- **Branch `relay-scaling`** (not merged, not pushed, no PR) carries the 6-phase scaling plan in `SCALING-PLAN.md`. Phases 0 to 4 are built. Phase 5 items done: token expiry and revocation recheck, MQTT auth, NATS permissions, cluster-wide signed login, capability-token hardening with signal-type scopes, and event replay (JetStream QoS, design in `QOS-REPLAY-DESIGN.md`). Both Phase 5 gates pass.

## 1. Finish the scaling branch

Small fixes found along the way, each with a test:

1. DONE 7258ac0: codec allocation amplification (a 3 byte frame reserved 8 MB).
2. DONE f222ac5: `adapter_tests.rs` compiles and runs in CI; each adapter feature builds alone.
3. DONE fde41b6: `DEFRA.md` and `docs/defra/state-store.md` describe the state store as built.
4. DONE fde41b6: stale poll-sync paragraph in `SCALING-PLAN.md`.

Decided 2026-12-05:

5. DONE: GET on an address with no value. A client opts in with the HELLO feature `notfound` (bit 0x01, free in 4.5 and ignored by 4.5 routers); the router then answers a miss with ERROR 201 carrying the address, and the client fails that GET at once. Clients that do not opt in get no reply, as from 4.5, so no existing client sees a new ERROR (they log every ERROR: console.error, warn, print). Rejected: an empty SNAPSHOT, because it carries no address and the router already sends an empty SNAPSHOT after WELCOME, so a client could not tell which GET it answers. The 5.0 Rust, JS and Python clients opt in; new `get_optional` (Rust), `getOptional` (JS core and SDK), `NotFoundError` (Python). All four pairings of 4.5.0 and 5.0 client and router pass the compat scenario.
6. DEFERRED, not on this branch: session resume token. Event replay already restores missed events. Keeping a session id across reconnects is an identity feature: it needs a design for binding the resume token to the auth token, expiry, presence ownership in a cluster (the newest registration currently wins), and what a stolen token allows (taking over a P2P identity). Build it when a user needs stable P2P identity across reconnects, with a written design first.

Larger follow-ups, can ship after the branch merges:

7. DONE 4acbd97, f677792: `clasp bridge -b PROTOCOL` runs any of the nine bridges against a router (it was a stub); protocol pages, CLI reference, docs-site configurator and the SDK's BridgeCommand now describe and generate the real command. Found and fixed on the way: MIDI output ignored the addresses input writes, HTTP GET used a different address than PUT, the Bridge app dropped MQTT credentials.
8. DONE: cross-pod late-joiner state for in-memory clusters. When a pod's bus interest in a subject goes from 0 to 1, it publishes a request on `clasp-state.req` for the pattern the subject covers (`clasp_bus::subject_pattern`), right after the SUBSCRIBE on the same NATS connection so no live write in between is missed. Every pod answers on the requester's `clasp-state.reply.<pod>` with the matching values that have an origin, as SET frames tagged with the minting pod, in chunks of at most 256 KB. Replies go through the live cross-pod SET path (`deliver_remote_set`): applied only if `(revision, origin)` is newer, delivered only if applied. Requests are paced per subject (one per second; a re-acquire inside the second sends one deferred request, never drops it). On by default; `Router::with_bus_state_sync(false)`, relay `--no-bus-state-sync`, and off with `--state-backend defra`. Not covered: GET without a subscription, values without an origin (`--persist` restores), TTL restarts on the fetching pod, unreachable pods. Tests: 6 loopback cluster tests, 9 unit tests (5 in clasp-bus, 4 in the router), all 11 mutants killed, the two-relay NATS test asserts it (5 ms), the shipped NATS config test covers the new subjects.
    Found on the way, not fixed: a client subscription registered before the client has processed the full SNAPSHOT that follows WELCOME is notified from that snapshot and again from its own SUBSCRIBE snapshot, so its callback sees a value twice. The same likely happens to every subscription on reconnect (resubscribes follow the WELCOME snapshot). Pre-existing; check the JS and Python clients and decide whether the WELCOME snapshot should only fill the cache.
9. DONE: MQTT and OSC adapter traffic and rule actions cross pods. Writes through `--mqtt-port` and `--osc-port` are published on the bus as SETs with their revision; MQTT SUBSCRIBE and OSC auto-subscribe take bus interest (`BusInterest::add`, refused MQTT filters get SUBACK failure at the subject limit), released on UNSUBSCRIBE, disconnect and the adapters' idle cleanup. The router hands its bus to the adapters in `serve_all` (`with_bus`, crate-private), which now also subscribes the mailbox and state-sync subjects for a pod serving only the adapters. Trigger rules (on_change, on_threshold, on_event) run only on the pod that took the write, so their SET and PUBLISH results go on the bus (`execute_rule_actions_across_pods`); `on_interval` rules stay pod-local on purpose (each pod's timer fires; sending them across would repeat each action once per pod), and the public `execute_rule_actions` keeps its signature and stays local. Not changed: MQTT and OSC writes still trigger no rules (as before). Tests: `adapter_cluster_tests.rs` (5, in the CI feature-gated step, now with `rules`), 10 mutants killed. The adapters' timed idle cleanup paths are not covered by a test (30 s and 10 s check intervals).
10. DONE: per-pod cap on distinct bus subjects (`--max-bus-subjects`, `Router::with_bus_subject_limit`, default unlimited).
11. CLOSED (decided 2026-12-05): delivery-time scope recheck. Scopes never change within a session: a token whose scopes change closes the session at the next recheck (error 301), and the client reconnects with the new scopes. Reopen only if scopes become mutable in place.
12. DONE: `max_subscriptions_per_session` is read (relay `--max-subscriptions`, default 1000), and `max_sessions = 0` means unlimited. Also fixed: MQTT UNSUBSCRIBE removed nothing.
13. DONE: an event too large for a LOGGED frame (within 8 bytes of the frame limit) is delivered unlogged. In a cluster it used to reach no one.

## 2. Bridge: all the protocols (needed by the other project's 1.14)

The Bridge app has forms for sACN and DMX, but the `clasp-service` binary it bundles is built with default features (osc, midi, artnet, mqtt, websocket, http). sACN, DMX, Socket.IO and lens exist only behind its `full` feature, and the release workflow never turns that on.

Turning on `full` is not enough for DMX: in `crates/clasp-bridge/src/dmx.rs` the ENTTEC DMX USB Pro and Open DMX / FTDI outputs are stubs that log "not yet implemented, using virtual mode" and send nothing. sACN is implemented.

Built 2026-12-04 (5634ac6, cb89776):

1. DONE USB DMX output in `clasp-bridge` (`dmx` feature): ENTTEC Pro Send DMX messages and raw Open DMX / FTDI framing with break and mark-after-break, reopen after unplug, serialport-based port listing on all platforms (no libudev needed). Tested with byte-level tests and a pty.
2. DONE `clasp-service` defaults include sACN, DMX and Socket.IO, so `release.yml` and the Bridge app packaging (both run a plain `cargo build -p clasp-service`) carry them. Lens stays opt-in.
3. DONE the service reports its protocols in `ready`; the app greys out and refuses the others.
4. DONE DMX docs page rewritten.

Fixed 2026-12-05: the app now sends the MIDI inputPort, the sACN universes, priority, source name, multicast, bind and destinations, and the Art-Net host and port (connections saved with the older single universe, bind or device fields run as before). Still not sent: namespaces and Art-Net subnet (the factory has no option for them); MIDI output ignores the device segment. (MQTT bridge TLS: DONE 2026-12-05, mqtts:// plus tls_ca option.)

Left:

5. Hardware check before release, on an ENTTEC DMX USB Pro and an Open DMX / FTDI cable: fixtures respond, the Open DMX break is long enough (the serial break mapping cannot be tested on a pty), unplug and replug recovers. Windows: port listing and 250000 baud on the FTDI driver.
6. A CI run of the release workflow's build matrix (macOS x64/arm64, Linux, Windows) to confirm sACN, serialport and Socket.IO build on every target.
7. Ship it in the next CLASP release (below).

## 3. Release

Needs an explicit go-ahead: PR of `relay-scaling` to `main`, then a release (crates, npm `@clasp-to/core`, Python, Docker, Bridge app). Release notes are listed in the project handoff (behavior changes from Phases 0 to 5, the replay wire additions, the Python reconnect fix).

Version numbers (upgrade audit, 2026-12-05). The wire protocol is compatible both ways: 4.5.0 Rust clients and routers, the published JS 4.3.2 client and the branch were run against each other. The Rust API is not:

- Rust crates must be **5.0.0**. `cargo semver-checks` against the crates.io 4.5.0 baselines reports breaks that cannot be avoided: new variants on exhaustive enums (`Message::Logged`, `MessageType::Logged`), new public fields on structs built with literals (`SubscribeOptions.resume`, `WebSocketConfig.max_frame_size`, caps token fields, defra config fields). Every one breaks code that matches exhaustively or builds the struct without `..Default::default()`. `Session::record_drop()` keeps its 4.5 signature (the typed form is `record_drop_of`).
- `@clasp-to/core` **4.4.0**: additions only (resumable subscriptions, LOGGED). The `Message` TypeScript union is wider, so an exhaustive `switch` with a `never` check stops compiling; note it.
- `@clasp-to/sdk` minor bump. Build `@clasp-to/crypto` before the SDK, or its `.d.ts` build fails (a build-order issue, not a type error).
- Python: PyPI is at 4.2.0; this release carries the reconnect and robustness fixes.

Behavior changes to put in the release notes:
- Security: in authenticated mode, the SNAPSHOT sent right after WELCOME held every param on the router, whatever the token's scopes (a `read:/public/**` token got `/secret/**` values at connect). It now holds only what a read or admin scope covers, the rule SUBSCRIBE uses. Present in 4.5 and earlier; every authenticated relay, including the demo relay, leaks until upgraded. A write-only token no longer gets values at connect (GET still works for it).
- Security: in authenticated mode, a pattern was checked against the token's scopes as if it were an address, so a `*` in a scope matched the `**` segment of a pattern. A `read:/public/*` token could SUBSCRIBE or REPLAY `/public/**`, or subscribe to `public/#` over MQTT, and read every level below; a federation peer could declare such a namespace. A pattern must now fall entirely inside a read or admin scope (new `Pattern::covers`, `Scope::allows_pattern`, `TokenInfo::has_scope_for_pattern`, `Session::may_read_pattern`). A pattern using `?`, `[...]` or `{...}` passes only the identical scope or one over `/**`. The same flaw let an `admin:/*` token through the relay's journal and registry APIs, which require admin over `/**`; it no longer does. Present in 4.5. A client that subscribed wider than its scope now gets ERROR 301 (MQTT: a failed SUBACK); one whose scopes covered its subscriptions sees no change.
- Security: ANNOUNCE and QUERY. In authenticated mode any token could announce a definition at any address, replacing another device's, and QUERY returned every definition whatever the token could read. Each announced signal now needs a scope that may write it (signal type included, as for a SET or PUBLISH of it), or the router answers ERROR 301 naming the address and registers none of the announcement. RESULT holds only definitions at addresses a `read` or `admin` scope covers. The registry's `max_signals` limit (10,000 by default, 100,000 on the relay) was never enforced, so any client, in open mode too, could grow it without bound until the signal TTL; an ANNOUNCE that would pass it now gets ERROR 429 and registers nothing. `RouterState::register_signals` returns whether it registered. No first-party client sends ANNOUNCE or QUERY to a router. The protocol spec listed ANNOUNCE as server to client; it now documents what the router does with it.
- Federation: a RequestSync pattern must fall inside a declared namespace by the same rule. A declared `/a/**/b` no longer covers `/a/x/c`, and an empty segment counts as a segment (`//sensors//temp` is not under `/sensors/**`).

- Idle sweep: a session quiet for `--session-timeout` gets a CLASP PING and a WebSocket ping, and is closed with ERROR 502 if neither is answered by the next sweep. On 4.5 it was removed silently after 300 s without outbound sends. WebSocket stacks answer the ping themselves, so 4.5 Rust and WASM clients (which ignore CLASP PING) stay connected. MQTT and OSC traffic counts as activity.
- An `admin` scope can subscribe. On 4.5 only a `read` scope could, so an admin token was refused SUBSCRIBE; `write` still cannot subscribe. Only widens what a token allows.
- `clasp bridge` binds the WebSocket and HTTP bridges to 127.0.0.1 by default; `-a 0.0.0.0:PORT` for other hosts.
- `clasp-bridge`'s default `dmx` feature now pulls `serialport`.
- `clasp pub` and `clasp sub` work (they were stubs).
- The relay Dockerfile needs Rust 1.88 (redis 1.8 in `full`).
- sACN channels move by one in both directions (the DMX start code is now sent and skipped, per the standard); anyone who compensated must undo it. sACN bidirectional now receives, unchanged universes are resent every 0.9 s, the sender uses an ephemeral port.
- Bridge app: sACN, Art-Net and MIDI connections now run with what their forms hold (universe list, priority, source name, listen host and port, MIDI input). A saved connection whose form values were ignored before (for example sACN universes 5, which ran on universe 1) now uses them.
- Bridge factory: an option of the wrong type fails the create with an error naming it (4.5 silently used the default). MQTT TLS schemes (mqtts://, ssl://, tls://) connect over TLS (4.5 `clasp bridge -b mqtt` did not run an MQTT bridge at all); ws:// and wss:// are an error. Art-Net and DMX floats round instead of truncating.
- Bridge app: a failed start shows the error instead of "running".
- GET on an address with no value: 5.0 clients fail it at once (Rust `get()` returns `ClientError::Other("no value at ...")`, JS rejects "No value at ...", Python raises `NotFoundError`) instead of timing out after 5 s, when the router is 5.0. Code that caught the timeout still catches this. Against a 4.5 router nothing changes. Wire addition: HELLO feature bit 0x01 `notfound`, and ERROR 201 sent only to clients that set it.
- clasp-core's `test_v3_benchmark_set_encoding` is an ignored benchmark now (it failed on busy machines).
- Late-joiner state between pods, on by default with a NATS bus: a pod that starts to need a subject fetches the values under it from the other pods, and subscribers get them as SETs right after their snapshot. New NATS subjects `clasp-state.req` and `clasp-state.reply.<pod>`: a NATS server with per-subject permissions must allow publish and subscribe on `clasp-state.>` (the shipped `nats-cluster.conf` does). Without it the server refuses them, each pod logs a "NATS server error: Permissions Violation" warning at startup and for each request, and the cluster behaves as before (checked with two relays on the previous config). During a rolling upgrade, 4.5 pods neither ask nor answer. Off with `--no-bus-state-sync`, and with `--state-backend defra`.
- `--rules` reads the documented file format (`{"rules": [...]}`, `"type": "on_change"` tags, optional `name` and `enabled`, `cooldown` in seconds). On 4.5 every documented example failed with "Failed to parse rules JSON": the relay only read a bare array in the Rust enums' own serde form, which still loads, rule by rule. New `clasp_rules::parse_rules_file`. Where the docs promised more than the engine does, the docs now say what it does: the threshold transform gives true above its value (strictly) and false otherwise, and a file asking for other outputs is refused at load; invert defaults to min 0, max 1; publish takes an optional `signal`. A test parses every rules file in the docs. A repeated or empty rule id is now refused at load; on 4.5 a later rule silently replaced an earlier one with the same id, and an interval timer was still registered for each copy. The docs Relay Configurator's rules output did not load either (its own field names, cooldown in ms, transforms as text expressions, ids that repeated after a reload); it now writes the file format, with a structured transform picker.
- MQTT and OSC adapter writes, and the actions of rules a write triggered, now reach other pods; MQTT subscribers and OSC peers receive writes from other pods. On 4.5 all of it was pod-local. `on_interval` rule actions stay pod-local.
- Pod ids must be unique per live process, as before, but now every pod hears every other pod's state requests, so two live pods sharing an id drop each other's signals as duplicates at once. The relay guarantees unique ids (random boot suffix); code that builds routers with `with_pod_id` must too.

Also:

- The workspace says `rust-version = "1.75"`, but the code needs 1.82 (`Option::is_none_or` in clasp-router and clasp-rules) and the relay 1.88. Raise it (or drop it) in the release.
- Found, not fixed: live delivery and the snapshot disagree on a trailing `**`. The subscription trie delivers `/a` to a `/a/**` subscriber (zero or more segments), while the SUBSCRIBE snapshot and scope checks use `glob_match`, where a trailing `**` needs at least one segment. So a `read:/a/**` token receives live writes to `/a` itself, which its scope does not cover, and a subscriber sees `/a` change without getting it in the snapshot. Making the trie need one segment changes what `/a/**` subscribers receive in every client; decide which meaning is the documented one first.
- Pre-existing, not CI-gated: `cargo clippy -p clasp-router --features quic -- -D warnings` fails (unused `QuicConfig` import, a redundant closure in `serve_quic`).
- DONE ee05475: the repo-root `Dockerfile` builds the relay (default target, carries the cluster crates) and the `clasp` CLI (`--target cli`) from the checkout. Publishing a `clasp-cli` image, the name the SDK's `BridgeCommand.toDockerCompose()` defaults to, is part of the release.
- DO marketplace deploy button uses a private snapshot ID.
