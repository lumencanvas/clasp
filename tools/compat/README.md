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
