# clasp-test

Checks a running CLASP router or relay from the outside: it connects as
ordinary clients, sends, reads back, and fails with a message when what
comes back is missing or wrong. A smoke test for a deployment, not a
conformance suite or a benchmark (for load, use [`clasp-bench`](../clasp-bench)).

```bash
cargo run -p clasp-test -- -u ws://localhost:7330 all
```

The output has this shape (each check prints its own times):

```
CLASP Test Utility

Running all tests...

Testing connection... PASS
Testing 100 parameters... PASS (<elapsed>ms)
Testing pub/sub with 200 messages... PASS (200 received, <elapsed>ms)
Testing latency (100 round trips)... PASS (avg: <avg>µs, min: <min>µs, max: <max>µs)

All tests passed!
```

It exits with status 1 at the first failure. `-v` logs the client's traffic
at debug level. Every address it writes is under `/test/`, so on a relay
with auth it needs a token, which it does not take yet: run it against an
open relay or router.

## Commands

| Command | Options | Checks |
|---|---|---|
| `all` | | `connect`, `params`, `pub-sub` (200) and `latency`, in that order |
| `connect` | | the handshake completes and the router assigns a session id |
| `params` | `-c` count (100) | sets `/test/param/N` to a map and reads three of them back unchanged |
| `pub-sub` | `-c` count (200) | one client emits events to `/test/pubsub/*`, a second receives every one within 5 s |
| `latency` | `-c` count (100) | a SET then a GET of the same address, timed together |
| `stress` | `-r` rate (1000), `-d` seconds (10) | SETs to one address at up to the rate; reports the rate reached |
| `multi-client` | `-c` clients (10), `-m` messages (100) | that many clients each set their own addresses at once |

## Bursts and the relay's send queue

The relay queues at most 256 messages for each client by default
(`--max-queued-messages`). Events sent faster than a client reads them
past that are dropped, and the client is told with ERROR 503. `pub-sub`
with a count above 256 can fail against a default relay for that reason:
the failure message says so. Raise `--max-queued-messages` on the relay to
test larger bursts.
