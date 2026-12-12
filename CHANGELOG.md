# Changelog

All notable changes to CLASP. Older entries are in `docs-archive/appendix/changelog.md`.

## [5.0.0] - Unreleased

Rust crates and `clasp-relay` 5.0.0, `@clasp-to/core` 4.4.0, `@clasp-to/crypto` 5.0.0, `@clasp-to/sdk` 5.0.0, `@clasp-to/relay` 0.2.0, Python 4.3.0, Arduino library 1.1.0. Minimum Rust 1.89.

The wire protocol stays compatible with 4.5 in both directions, except E2E encryption (wire v2). What an existing app or deployment has to change is in [Upgrading to 5.0](docs/reference/upgrading-to-5.0.md).

### Security

- Read scopes and the app config's visibility and redaction rules now apply to every frame a session is sent: live SET and PUBLISH, bundles, gestures, rule actions, MQTT and OSC, other pods, LOGGED, REPLAY, QUERY, federation. They applied only to snapshots and GET.
- The snapshot after WELCOME holds only what the token may read.
- GET needs a `read` or `admin` scope; `write` no longer allows it.
- A subscription or REPLAY pattern must fall inside a read scope as a pattern (`read:/a/*` no longer covers `/a/**` or `/a/x**`). Capability token delegation follows the same rule.
- REPLAY returns only entries the pattern matches and the session may read (the SQLite and DefraDB journals over-matched).
- ANNOUNCE needs write access to the announced address; QUERY returns only readable definitions; the signal registry's size limit is enforced.
- Federation peers need a `federation:` scope (or admin) in authenticated mode.
- Relay guests: the relay chooses guest ids and returns a `guest_secret`; a client can no longer take another guest's id.
- Relay auth: no app config means no scopes (it meant `read:/** write:/**`); the app config is read only from `--app-config`; `--no-guest` and `--no-register`; `--trusted-proxy` for rate limits behind a proxy; Argon2 off the async runtime with fair queuing; login failures no longer lock out other users or reveal which usernames exist.
- Relay tokens: `--token-ttl 0` refused, signed tokens without expiry invalid, `--token-audience`, entity tokens expire (30 days by default), `POST /auth/logout` and `POST /auth/revoke`.
- Admin APIs (`/auth/revoke`, entities, journal) only on `--admin-port` (loopback by default); health and metrics on loopback by default; HTTP listeners have timeouts.
- `POST /api/entities/{id}/token` removed (it took a private key over the network).
- MQTT uses `--cert`/`--key` (TLS only when set); an authenticated relay refuses plaintext MQTT and OSC unless explicitly allowed.
- Rendezvous is off unless `--rendezvous-port`; unregister and refresh need the registration secret; with auth, register and discover need a token.
- Write-rule refusals no longer reveal whether hidden state exists; session ids are no longer sent to other clients.
- E2E wire v2 (`clasp-crypto`, `@clasp-to/crypto`): signed and addressed key exchange, identity-key TOFU, replacements only from pinned members, envelopes bound to address and sender, HMAC password proofs with nothing derived from the password published.
- Key files and token stores are written 0600.
- HTTP bridge: loopback by default, bearer token, CORS only for listed origins.
- Bridge app: log text rendered as text, no navigation or new windows, file access limited to picked files, Electron 43 with fuses.
- CI and release: actions pinned to SHAs, `cargo audit` gate, signed checksums and images, demo deploy checks the SSH host key.

### Breaking

- Addresses and patterns must start with `/`, and are limited to 1024 bytes, 64 segments and 8 `**` (ERROR 200).
- A trailing `**` matches one or more segments everywhere: `/lights/**` no longer matches `/lights`.
- E2E wire v2 does not interoperate with v1.
- Rust API: new enum variants (`Message::Logged`, `MessageType::Logged`, `Action::Federation`); new struct fields; `Session::send` family replaced by the router's `Deliverer`; `StateStoreConfig.max_bytes`; `TokenSigner::issue` takes a `Duration`; `health_router` replaces `start_health_server`; `GestureRegistry::process` takes the session; `Session::take_rate` replaces `check_rate_limit`.
- Relay flags: see the upgrade guide (`--app-config`, `--admin-port`, health and metrics hosts, MQTT and OSC on authenticated relays, rendezvous, federation token scopes). App config rule paths with `**` before the last segment are refused.
- `clasp http --cors` removed; `clasp bridge` binds 127.0.0.1.
- sACN channels move by one (start code handled per the standard).
- Lock refusals are ERROR 401 (was 400).
- `@clasp-to/sdk`: `RelayBuilder.journal()` takes only a path; the log level goes in `RUST_LOG`.
- Chat app: room E2E on `@clasp-to/crypto` v2 with new `chat.json` scopes; room and namespace meta carry `passwordSalt` and `passwordCheck`.

### Added

- Resumable subscriptions and LOGGED events (`@clasp-to/core` 4.4.0, Rust, Python).
- GET of a missing address fails at once against a 5.0 router (HELLO feature `notfound`).
- Late-joiner state between pods over NATS (`clasp-state.>`), and MQTT, OSC and rule writes across pods.
- `--rate-limit` and `--rate-burst` (token bucket, open mode too); `--max-params`, `--max-state-bytes`; `--journal-max-entries` with automatic compaction; `--max-sessions` on `clasp-router`.
- `--rules` reads the documented file format.
- `clasp pub` and `clasp sub`; `clasp token entity mint --audience`.
- `egress-oracle` test feature that checks every frame against scopes and policy.
- JS SDK: `discover()` against the relay's rendezvous server; `RelayBuilder` `noGuest()`, `noRegister()`, `healthHost()`, `toEnvVars()`.
- `@clasp-to/crypto`: `onGroupKey` callback.
- `clasp_embedded::pattern::matches`.

### Fixed

- Journal recovery restores the newest value of each param (only the first write since the last snapshot came back).
- Large snapshots are split by size (frames past the payload limit were dropped silently).
- Subscription callbacks are not called again for values the client already has; a throwing JS callback no longer stops other subscriptions.
- Pattern matching is the same in the router, snapshots, scopes, journals and every client (JS, Python, Rust, Arduino, embedded, Bridge app).
- `max_sessions` holds under concurrent connects and covers QUIC.
- Rust `Clasp::close()` closes the connection.
- Rust `CryptoClient` sends maps, so JS peers can decrypt them.
- OSC adapter strips the configured namespace (it stripped a fixed `/osc`).
- Idle sessions are pinged before being closed (ERROR 502).
- Gestures are keyed per session; a second client with the same gesture id no longer ends the first one's.
- `--rules` examples from the docs load; repeated rule ids are refused.
- Bridge factory option types are checked; MQTT TLS schemes work; Art-Net and DMX round floats.
- Bridge app connection forms are used as entered; `clasp-router` flags it passed that did not exist.
- Python `__version__` matches the package.
- Chat app: password rooms and namespaces ask for their password again on a 5.0 relay; nothing is sent in the clear in an encrypted room without a key.

### Performance and limits

- Subscription matching is an automaton, linear in the address (nested `**` stalled the router).
- WebSocket and QUIC handshakes run in their own tasks with timeouts and a cap on pending handshakes.
- Outbound queues are bounded in bytes, with a write timeout; one WebSocket message is one CLASP frame.
- MQTT and OSC servers: connection deadlines, malformed-packet handling, session caps, OSC nesting limit.
- The param store evicts per namespace and is bounded in bytes.
- The journal appends from one ordered, bounded queue; SQLite journal and registry work run on the blocking pool.
- The NATS bus never blocks publishers; bus interest changes do not wait on NATS; the relay retries NATS at startup and accepts several servers.
- REPLAY and the admin journal API return at most 1000 entries a request.

### Dependencies and build

- Rust 1.89 minimum (rusqlite 0.44, async-nats 0.53); CI builds on 1.89.
- RustSec fixes across both lockfiles; wasmtime 36 LTS; rumqttc 0.25; p256 and k256 0.14.
- Lockfiles committed, builds `--locked`; images and actions pinned; relay images run as uid 999.
- `cargo publish --workspace` publishes every crate in one step.
