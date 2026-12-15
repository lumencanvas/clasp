# clasp-bench

A load generator for CLASP routers and relays. One process drives many
connections, each a small task speaking the binary codec directly over a
WebSocket. A scenario file says what the connections do; the result is JSON.

```sh
cargo build --release -p clasp-bench
./target/release/clasp-bench example fanout > my-fanout.json
./target/release/clasp-bench run tools/clasp-bench/scenarios/fanout.json \
  --set url=ws://10.0.0.5:7330 --set connections=5000 --out fanout-result.json
```

A one-line summary goes to standard error; the full result goes to `--out` or
standard output. Any field of the scenario can be overridden with
`--set key=value` (the value is JSON, or a bare string).

## Scenarios

| kind | connections | what it measures |
|---|---|---|
| `idle` | clients that connect, optionally subscribe, and wait | connection density, connect latency, memory per connection, whether everyone is still in at the end (a PING round trip) |
| `fanout` | subscribers to one address, plus one publisher | delivery to many: latency, delivered per second, losses |
| `fanin` | publishers, each to its own address, plus one subscriber to all | one busy subscriber |
| `rooms` | clients in rooms of `room_size`; each publishes to its room and subscribes to it | the usual app shape |
| `reconnect_storm` | clients that connect, then all drop and come back | accept and handshake under a burst |

`scenarios/` has the M2 set: `idle-subscribed`, `idle-bare`, `fanin`,
`fanout`, `rooms`, `reconnect-storm` and `slow-consumers`.

Scenario fields (defaults in brackets):

- `name`, `kind`, `connections`: required.
- `url` [`ws://127.0.0.1:7330`]: `ws://` or `wss://`.
- `token`: sent in HELLO by every client.
- `tls_accept_invalid_certs` [false]: for a self-signed certificate.
- `signal` [`event`]: `event` sends PUBLISH events, where every message should
  arrive and a sequence gap is a loss. `param` sends SETs, where the router may
  coalesce updates for a slow subscriber and a gap is a coalesced update.
- `rate` [10]: messages per second per publisher. `payload_bytes` [0]: padding
  added to each value.
- `acks` [false]: ask for an ACK to every SET, as clients older than 5.0 do.
  Off, the HELLO lists `noack`, as 5.0 clients do.
- `room_size` [50], `slow_fraction` [0]: the share of subscribers that stop
  reading once connected (spread evenly).
- `duration_secs` [30], `warmup_secs` [5], `drain_secs` [2]: traffic before
  `warmup_secs` is not counted; `drain_secs` waits for messages in flight.
- `connect_rate` [500]: new connections per second while ramping up.
- `connect_timeout_secs` [10]: per handshake.
- `subscribe` [true]: idle clients subscribe to an address of their own.
- `storm_spread_secs` [1 for a storm]: the window the reconnects are spread
  over, 0 for all at the same instant. `reconnect_retries` [5]: retries after a
  failed reconnect, with backoff from 100 ms.
- `local_addrs` [none]: local IP addresses to spread connections over. One
  source address reaches one router address through about 28,000 ephemeral
  ports, so 50,000 connections need two or more (on Linux any `127.x.y.z`
  works locally; on another machine add addresses to the interface).
- `relay_pid`: a local router's pid, to sample its resident memory.
- `address_prefix` [`/bench`].

## Reading the result

- `connects`: attempts, failures by kind (`timeout`, `refused`, `reset`,
  `closed`, `router_error`, `no_local_port`, `fd_limit`, `no_answer`) and
  connect latency (TCP, WebSocket upgrade, HELLO to WELCOME) in microseconds.
- `traffic`: `sent` and `delivered` in the measured window, `expected`
  deliveries (each reading subscriber, a client's own messages excepted),
  delivery latency (one way, sender and receiver share a clock), `send_lag_us`
  (how late publishers sent against their schedule), `gaps`, `reordered`, and
  connections the router closed during the run.
- `client.cpu_per_sec`: CPU seconds this process used per second. Near the
  number of cores, or a growing `send_lag_us`, means the load generator is
  the limit, not the router.
- `relay` (with `relay_pid`): resident memory before connecting, once
  connected, at its peak and at the end. `per_connection_kb` is only
  meaningful for the first run against a freshly started router, since an
  allocator keeps memory it has freed.

## Router settings

- The relay accepts 1000 clients by default; pass `--max-sessions 0` for more.
- Auth mode: start the relay with `--auth-port` and an app config, take a
  guest token, and pass it as `token`. `configs/bench-app.json` grants
  `/bench/**` and puts a write rule on every rooms address, so the rooms
  scenario also measures write-rule checks:

  ```sh
  clasp-relay --max-sessions 0 --auth-port 7331 \
    --app-config tools/clasp-bench/configs/bench-app.json
  TOKEN=$(curl -s -X POST localhost:7331/auth/guest -d '{}' \
    -H 'content-type: application/json' | jq -r .token)
  clasp-bench run tools/clasp-bench/scenarios/rooms.json --set token=$TOKEN
  ```

## Running locally on macOS

Results on a laptop are for checking the tool, not for numbers. macOS limits
the listen backlog to `kern.ipc.somaxconn` (128), so a reconnect storm with no
spread sees resets; Linux allows 4096. Subscribers that stop reading fill the
kernel's socket buffers on the loopback, and macOS then refuses writes on every
socket (`No buffer space available`), so `slow-consumers` belongs on Linux.
Raise the open file limit with `ulimit -n` before large runs; the tool raises
its own soft limit to the hard one.
