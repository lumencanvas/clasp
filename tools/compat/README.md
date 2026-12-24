# Cross-version checks

Run before a release: every published client against the new relay, and
every new client against the last released relay. The wire protocol is
meant to stay compatible both ways (see `docs/reference/upgrading-to-5.0.md`).

```
tools/compat/run.sh /path/to/clasp-relay-4.5.0 deploy/relay/target/release/clasp-relay
```

Clients: `@clasp-to/core` 4.3.2 and the current JS client, `clasp-to`
4.2.0 and the current Python client, `clasp-client` 4.5.0 and the current
Rust client. Each checks, in open mode: SET (last value wins), string and
map values, events, streams, gestures, bundles, that a trailing `**` does
not match the parent, GET by the writer and by another client, a GET of a
missing address, and that a late joiner gets current values but no events.

`legacy-compat.mjs` checks, for `@clasp-to/core` 3.3.2, 4.0.3, 4.3.1,
4.3.2 and the current client, what unchanged 3.x and 4.x apps rely on:
addresses and patterns without the leading `/` (a SET then GET, a
subscription, an event, a slashed subscriber of a bare write, a bare `**`,
a GET by another client), that callbacks hear current values again after a
reconnect, and both timeline call shapes. `py_legacy.py` checks the same addresses
for `clasp-to` 4.2.0 and the current Python client.

`sdk-compat.mjs` runs the published `@clasp-to/sdk` 4.5.0 twice: as npm
installs it today, and with the current `@clasp-to/core` in place of the
one npm chose. The SDK asks for `@clasp-to/core ^4.1.0`, so an app's next
fresh install gets 4.4.0 once it is released. It checks SET, GET, events,
streams and bundles through the SDK, and two `@clasp-to/crypto` 4.3.0
peers (wire v1) exchanging a key and an encrypted value.

`relay-upgrade.sh OLD_RELAY NEW_RELAY` upgrades a relay in place: the
old one, started with `--auth-port` and `--persist` and no app config as
the 4.5 Marketplace setup wrote them, registers an account and takes one
param of each value type; the new one starts with the same command line
on the same files. The account must log in and every param must be back.
The old relay's token is refused, since tokens lived in its memory, so
apps log in again. `run.sh` runs it last.

A 4.5.0 relay binary: `git archive v4.5.0 deploy/relay | tar -x -C DIR`,
delete the `[patch.crates-io]` table from `DIR/deploy/relay/Cargo.toml` so
it builds from the published 4.5 crates, then `cargo build --release` there.

Results on 2026-12-18 (relay at 078f503): every check passes both ways,
except two that are expected:

- A GET of a missing address fails at once only when client and relay are
  both 5.0 (HELLO feature `notfound`); otherwise it times out after 5 s, as
  in 4.5.
- `clasp-to` 4.2.0: a client's GET of an address it wrote itself times
  out, against the 4.5 relay as well. A bug in that client, fixed in 4.3.0.

Results on 2026-12-23 (legacy checks, relay with the compatibility pass):
every client passes all nine against the current relay. Against 4.5, the
four that need a subscription without the slash fail for every client (4.5
refused it with ERROR 202 and cut the first character off what it
delivered); the other five pass.

Results on 2026-12-23 (upgrade, 4.5.0 to the relay at 94042a6): the
account logs in, all seven params are back, the 4.5 token is refused, and
the 5.0 relay logs three warnings about the 4.5 command line.

Results on 2026-12-23 (`sdk-compat.mjs`): all eight checks pass with SDK
4.5.0 and core 4.3.2 against both relays, and with core 4.4.0 against the
current relay. Not checked: an SDK 4.5.0 `room()` between two fresh
clients did not decrypt within a few seconds against the 4.5 relay either.

Results on 2026-12-23 (`py_legacy.py`, `clasp-to` 4.2.0): all three pass
against the current relay; against 4.5 the bare subscription gets nothing
and only the GET passes.
