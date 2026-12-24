---
title: Upgrading to 5.0
description: What an app, device or deployment on CLASP 4.x has to change for 5.0, and what it can now use
order: 12
---

# Upgrading to 5.0

What changes for an app, device or deployment that already uses CLASP 4.x or 3.x, and what you have to do about it. The full list of changes is in [CHANGELOG.md](https://github.com/lumencanvas/clasp/blob/main/CHANGELOG.md). Each item says whether you **must change something**, **should check something**, or **need do nothing**.

## Who has to do what

| You run | Upgrade effort |
|---|---|
| An app on a relay someone else runs, such as the public `relay.clasp.to` | Usually none: 3.x and 4.x clients keep working when the relay moves to 5.0 (checked with `@clasp-to/core` 3.3.2, 4.0.3, 4.3.1 and 4.3.2, `clasp-to` 4.2.0 and `clasp-client` 4.5.0, see [`tools/compat`](https://github.com/lumencanvas/clasp/tree/main/tools/compat)). What a 5.0 router does differently for an unchanged client: [addresses](#addresses-and-patterns), [`**` matching](#a-trailing--no-longer-matches-the-parent), [rate limit](#rate-limit), [scheduled bundles](#scheduled-bundles-are-scheduled), [`maxRate`](#maxrate-and-epsilon-now-work). |
| A browser or Node app on `@clasp-to/core` with plain SET, GET, EMIT, SUBSCRIBE | Usually none. Check [addresses](#addresses-and-patterns), [`**` matching](#a-trailing--no-longer-matches-the-parent) and [callbacks on reconnect](#a-callback-gets-each-value-once-per-connection). |
| An app that uses E2E encryption (`@clasp-to/crypto`, `clasp-crypto`) | **Must upgrade every peer at the same time.** See [E2E wire v2](#e2e-encryption-wire-v2). |
| An app with logins on `clasp-relay` (`--auth-port`) | **Must check** the relay flags and token scopes. See [Relay](#relay-operators). |
| A Rust program built on the CLASP crates | **Must** move to 5.0 crates and Rust 1.89, and fix compile errors. See [Rust API](#rust-api). |
| A `clasp-relay` or `clasp-router` deployment | **Must check** flags, ports, Docker volume ownership. Follow [Upgrade a relay, step by step](#upgrade-a-relay-step-by-step); details in [Relay](#relay-operators) and [Deployment](#deployment). |
| A DigitalOcean Marketplace relay made with 4.5 | **Should check.** It runs `:latest`, so a pull after the release runs 5.0. That starts with its 4.5 flags, reads them as 4.5 did and logs a warning for each. Pin the image first so you can roll back: see [step 1](#upgrade-a-relay-step-by-step). |
| Protocol bridges (HTTP, WebSocket, sACN, MQTT, DMX) | **Must check** the HTTP bridge and sACN. See [Bridges](#bridges). |
| MQTT clients of an authenticated relay | **Must** give each one a token with scopes, or let clients without a password in with `--mqtt-anonymous-scopes`. See [Tokens and scopes](#tokens-and-scopes). |
| A cluster (NATS bus, several pods) | New in 5.0, nothing to upgrade. See [Clusters](#clusters) for how it differs from a single relay. |
| Arduino or `no_std` devices | Usually none. Check [`**` matching](#a-trailing--no-longer-matches-the-parent). |

## Upgrade a relay, step by step

For whoever runs `clasp-relay`. Do the steps in this order. Expect a few minutes of downtime; clients reconnect by themselves, and users with a login or guest token log in again. Accounts (`--auth-db`) and params (`--persist`) carry over: `tools/compat/relay-upgrade.sh` starts 4.5 and then 5.0 on the same files and checks both.

The commands use the Marketplace layout: compose folder `/opt/clasp`, data folder `/var/lib/clasp`. For `deploy/droplet` they are `/opt/clasp/deploy/droplet` and `/mnt/clasp_data/relay`.

### 1. Pin the image you run now

The compose files of 4.5 name `clasp-relay:latest`. Once 5.0 is released, `:latest` is 5.0, and any `docker compose pull`, or a new droplet from the old files, starts 5.0 with 4.5 flags. It starts with them (see [step 3](#3-check-your-flags)), but you upgrade when you choose, and you need the old image to roll back. So first replace the tag with the digest of what runs today:

```bash
cd /opt/clasp
ID=$(docker inspect --format '{{.Image}}' "$(docker compose ps -q relay)")
docker image inspect --format '{{index .RepoDigests 0}}' "$ID"
# ghcr.io/lumencanvas/clasp-relay@sha256:...   put this on the relay's image: line
```

Do not run the 4.5 `clasp-setup` again: it writes `:latest` back.

### 2. Back up

Stop the relay first, so the files are complete, and keep the old configuration:

```bash
umask 077
docker compose stop -t 45
tar -C /var/lib -czf /root/clasp-data-4.5.tgz clasp
cp -a /opt/clasp /root/clasp-conf-4.5
cp -a /usr/local/bin/clasp-setup /root/clasp-setup-4.5      # Marketplace only
docker compose start
```

Copy both to another machine. Anything written after this backup is lost if you roll back. [Operations](../deployment/operations.md#back-up) says what each file is.

### 3. Check your flags

A 5.0 relay given a 4.5 command line starts and behaves as 4.5 did. Each option it reads the 4.5 way logs a warning (`docker compose logs relay | grep WARN`) that names the option to use instead. Reading them so is deprecated: a later major version refuses them, so change them when you can.

| You have | 5.0 does, as 4.5 did | Change it to |
|---|---|---|
| No `--app-config` | Uses the one `*.json` file in `/etc/clasp` (the Docker image holds `chat.json` there) or else `./config`, if the folder holds exactly one. | `--app-config <file>`. |
| `--auth-port` and no app config at all | Gives every guest, registered user and login `read:/**` and `write:/**`: anyone who reaches the auth port can read and write everything. | `--app-config` with `scopes`, or `--no-guest --no-register`. |
| `--mqtt-port` with `--auth-port`, without TLS | Serves MQTT in the clear. **Not as 4.5:** MQTT clients now need a token as the password (4.5 let them in without one, with full access). | `--mqtt-tls` with `--cert` and `--key`, or `--allow-plaintext-mqtt` to accept it. For devices without a token, `--mqtt-anonymous-scopes` with the topics they use (or `--allow-anonymous-mqtt` for the whole MQTT namespace). |
| `--osc-port` with `--auth-port` | Serves OSC without tokens. | Drop OSC, or `--allow-unauthenticated-osc` to accept it. |
| `--token-ttl 0` with `--auth-port` | Tokens last a year (4.5: forever). | A lifetime in seconds. |
| `--persist-interval 0` | Writes a snapshot every 30 s (4.5 wrote none until shutdown). | At least 1. |
| `--cert` and `--key` with nothing to use them | Ignores them. They do not turn on TLS for MQTT: in 4.5 they were for QUIC only. | `--ws-tls` for `wss://`, `--mqtt-tls` for MQTT over TLS, or remove them. |
| An `--admin-token` file without a `cpsk_` token | Runs without an admin token. 4.5 loaded such a file and never accepted the token; the 4.5 `clasp-setup` wrote files like this. | Delete the file; the relay writes a new token. |
| `--trust-anchor` or `--registry-db` without `--auth-port` | Runs open: it checks no tokens and lets every client in. | Add `--auth-port`. |
| A 4.5 flag for a feature your binary was built without (`--journal`, `--rules`, `--lenses`, `--trust-anchor`, `--registry-db`, `--federation-hub`, `--metrics-port`, `--quic-port`, `--mqtt-port`, `--osc-port`, `--rendezvous-port`; the default build has only WebSocket and rendezvous) | Ignores it. 5.0's own flags for a missing feature (`--nats-url`, `--redis-url`, `--token-signing-key`, a `defra` backend) still stop the relay. | Build with that feature or `--features full`, or use the Docker image, which has them all. |
| An app config rule path with `**` before its last segment | Applies the rule to everything under the part before `**`. | Put `**` last. |
| Two rules in the `--rules` file with the same id | Uses the later one. | Give each rule its own id. |

The relay still exits at startup, with the reason as the last log line, for what 4.5 did not start with either (an app config that does not parse) and for misuse of 5.0 flags (`--mqtt-tls` without a certificate, `--admin-port` without `--auth-port`).

These do not stop the relay, but change what works: health and metrics now listen on 127.0.0.1 (`--health-host`, `--metrics-host`), the registry and journal APIs moved to `--admin-port`, and rendezvous is off unless `--rendezvous-port` is set. Behind a proxy, add `--trusted-proxy`. The full list is in [Relay operators](#relay-operators).

### 4. Install 5.0

**Marketplace.** Get the 5.0 `clasp-setup` and run it. It stops the old relay, asks its questions again (it does not remember your answers; have `/root/clasp-conf-4.5/docker-compose.yml` open), replaces an admin token the relay cannot use, gives the data folder to the relay's user, and writes a new compose file with the right flags:

```bash
curl -fsSL https://raw.githubusercontent.com/lumencanvas/clasp/v5.0.0/deploy/marketplace/digitalocean/files/clasp-setup \
  -o /usr/local/bin/clasp-setup
clasp-setup
```

Say yes to the app config question if people register or use guest access: without one the script turns both off. If you have no app config file yet, it creates an empty one, whose tokens grant nothing until you add `scopes` (see [App Config](../server/app-config.md)). If you had chosen DefraDB as the journal, 4.5 never turned the journal on; 5.0 does, and it starts empty.

**`deploy/droplet`.** Stop the old containers with the **old** compose file, then update. The new file gives its network a fixed subnet (172.29.0.0/24), so the old network has to be gone first:

```bash
cd /opt/clasp/deploy/droplet
docker compose down -t 45
git checkout -- docker-compose.yml          # drops the digest from step 1
git fetch --tags && git checkout v5.0.0
grep RELAY_IMAGE .env                       # if set, it wins over the 5.0.0 tag: remove it
chown -R 999:999 /mnt/clasp_data/relay
docker compose pull
docker compose up -d
```

The new file no longer serves OSC. If another network on the machine uses 172.29.0.0/24, change the subnet, Caddy's address and `--trusted-proxy` together.

**Your own compose file.** The same: `docker compose down` with the old file, change the image to `ghcr.io/lumencanvas/clasp-relay:5.0.0` and the flags as in step 3, `chown -R 999:999` the data folder, then `docker compose up -d`. A plain `up -d` is enough if you do not change the network.

**A binary under systemd.** Stop the service, replace the binary with one built with `--features full` (Rust 1.89 or later), change the flags, start it.

### 5. Verify

```bash
docker compose ps                             # running, not restarting
docker compose images relay                   # 5.0.0
docker compose logs --since 5m relay          # no "Error:" line, "Restored N params"
```

Then, with a real client: connect, log in, read a param that existed before the upgrade, write one and see it arrive. Check each MQTT device. If you use encrypted rooms or groups, every peer has to be on 5.0 (see [E2E wire v2](#e2e-encryption-wire-v2)).

If params are missing, look in the data folder for `state.json.corrupt-...`. A snapshot that does not parse is now renamed and kept, and the log says so; 4.5 overwrote it.

### 6. Roll back, if you have to

**Going back from 5.0 to 4.5 has not been rehearsed.** It should work, because you put back the same image and files, but try it on a copy first if the relay matters.

```bash
cd /opt/clasp
docker compose logs relay > /root/clasp-5.0.log
docker compose down -t 45                     # with the 5.0 file still in place
mv /var/lib/clasp /var/lib/clasp-5.0
tar -C /var/lib -xzf /root/clasp-data-4.5.tgz
cp -a /root/clasp-conf-4.5/docker-compose.yml /root/clasp-conf-4.5/Caddyfile /opt/clasp/
docker compose up -d
```

The old compose file has the digest from step 1. Do not start 4.5 on the data folder 5.0 has written to. Accounts and params made since the backup are lost. On `deploy/droplet`, also check out the old commit.

## Wire compatibility

The CLASP wire protocol is compatible both ways. A 4.5 client talks to a 5.0 router, and a 5.0 client talks to a 4.5 router. You can upgrade routers and clients in any order, with one exception: **E2E encryption** (wire v2) is not compatible with 4.x, so every peer in an encrypted group upgrades together. A relay can move to 5.0 under a 4.x encrypted group: the router only carries the envelopes, and `@clasp-to/crypto` 4.3.0 peers exchange keys and values through a 5.0 relay as before.

Clustering over NATS is new in 5.0. A 4.5 relay cannot join a 5.0 cluster; replace a single 4.5 relay with a single 5.0 relay first, then add pods.

Things a 5.0 router now refuses or answers differently are listed below; most only affect apps that relied on something the spec already said was not allowed.

## Versions

| Package | 4.x | 5.0 release | Kind of change |
|---|---|---|---|
| Rust crates (`clasp-*`) | 4.5.0 | 5.0.0 | Breaking API |
| `clasp-relay` | 4.5.0 | 5.0.0 | Breaking flags and defaults |
| `@clasp-to/core` | 4.3.2 | 4.4.0 | Additions only |
| `@clasp-to/crypto` | 4.3.0 | 5.0.0 | Breaking (wire v2) |
| `@clasp-to/sdk` | 4.5.0 | 5.0.0 | Breaking (crypto v2, `RelayBuilder`) |
| `@clasp-to/relay` | 0.1.0 | 0.2.0 | Follows the SDK |
| Python `clasp-to` | 4.2.0 | 4.3.0 | Additions and fixes |
| Arduino library | 1.0.0 | 1.2.0 | See [Arduino and embedded](#arduino-and-embedded) |

Minimum Rust version is now **1.89** (SQLite and NATS dependencies need it).

## Coming from 3.x

Upgrade as from 4.x: what changed from 3.x to 4.5 only added to the client APIs and the relay's flags.

- `@clasp-to/core` 3.x: 4.4.0 keeps every export and method of 3.3.2 and adds to them. Read [Clients](#clients).
- Python `clasp-to` 3.x: 4.3.0 keeps every method and adds keyword options (`set(..., ttl=, absolute=)`). Read [Clients](#clients).
- A 3.x relay: every flag of the 3.4 relay, the `--port` alias included, exists in 5.0. Follow [Upgrade a relay, step by step](#upgrade-a-relay-step-by-step).
- Rust crates 3.x: move to 5.0. [Rust API](#rust-api) lists what changed since 4.5; the changes from 3.x to 4.5 are in the [release notes](https://github.com/lumencanvas/clasp/releases).

## Clients

These apply to every client: JS, Python, Rust, embedded.

### Addresses and patterns

**Must check** if you build addresses from user input or other systems.

- An address or pattern should start with `/`. One sent without it still works: a 5.0 router adds the `/` (`a/b` is stored and matched as `/a/b`) and sends your client back the spelling it used, so a 4.x app that writes `room/x` and subscribes to `room/**` keeps working, and now works with apps that write `/room/x` too. On 4.x such a SUBSCRIBE was refused with ERROR 202 and a delivered address lost its first character. Leaving the slash off is deprecated: write it in new code.
- An address or pattern is at most 1024 bytes, 64 segments and 8 `**`. Over a limit: ERROR 200.
- An address with an empty segment in the middle (`/a//b`, for example from an empty field in an app) works as in 4.5 on one relay. It is deprecated: a cluster cannot carry it between pods, so it reaches only the clients on the pod it was written to.
- MQTT and OSC namespaces set without the slash (`--osc-namespace osc`) are fixed up for you.

### A trailing `**` no longer matches the parent

**Should check.** `/lights/**` matches `/lights/a` and `/lights/a/b` but not `/lights` itself. Live delivery always worked this way; the snapshot, scopes and the JS and Rust clients did not, so a 4.x JS or Rust callback on `/lights/**` could see `/lights`. If you need the parent, subscribe to `/lights` too.

Related fixes that may change what a callback sees:

- A `**` in the middle (`/a/**/b`) matches zero or more segments everywhere, so `/a/b` matches. The JS client missed this before.
- A partial wildcard (`/zone5*/level`) matches within one segment, in every client and the router.
- A `**` inside a segment (`/a/b**`) stays in that segment.
- MQTT keeps its own rule: `a/#` matches `a`.
- App config rules (`write_rules`, `snapshot_*`) keep theirs: a final `**` matches the parent too.

### A callback gets each value once per connection

**Need do nothing.** A subscription callback used to be called for a value by every snapshot that held it: the one after WELCOME and the one each SUBSCRIBE gets, so a subscription made before connecting saw each value twice, and again twice after each reconnect. The 5.0 clients (JS `@clasp-to/core` 4.4.0, Python, Rust) call it once per connection: once after connecting, and once more after each reconnect, so an app that clears what it shows when the connection drops can still redraw from the callbacks. The snapshot of a newer overlapping subscription does not repeat a value an older one already had at the same revision. To act on every successful connect, use JS `onConnect` (not `onReconnect`, which runs before each attempt) or Python `on_connect`.

### GET on a missing address fails at once

**Need do nothing** unless you depend on the delay. Against a 5.0 router, a 5.0 client's GET of an address with no value fails right away (JS rejects with "No value at ...", Python raises `NotFoundError`, Rust returns an error) instead of timing out after 5 s. Code that caught the timeout still catches it.

### No ACK for each SET

**Need do nothing** unless your code reads the ACK of a SET. A 5.0 client's HELLO lists the `noack` feature, so a 5.0 router no longer answers each SET or BUNDLE that succeeds with an ACK; a refused one still gets its ERROR. None of the 5.0 clients (Rust, JS, Python, `clasp-embedded`, Arduino) read those ACKs. Your own client gets ACKs as before unless its HELLO lists `noack`; set it if you ignore them, since the ACKs cost the router about a third of its CPU under a heavy write load.

### `maxRate` and `epsilon` now work

**Check** subscriptions that pass `maxRate` (JS, Python), `SubscribeLimits` (Rust) or `max_rate` and `epsilon` (protocol): routers before 5.0 ignored them and sent every update, a 5.0 router honors them. With `maxRate: 30` a subscriber gets at most 30 updates a second for each address, and always the latest value last; with `epsilon` it skips numeric changes smaller than that (a param's value or a stream sample's). Only params and streams are thinned, and limits apply per connection: when several of a client's subscriptions match an address, the least restrictive one applies to all of them. If you passed them without meaning it, remove them. See the Subscribe section of the protocol spec.

### GET returns the current value

**Need do nothing.** A client's `get` (JS, Python, Rust) answered from its cache whenever it held a value, but the router sends changes only to subscribers, so a value cached without a subscription (every visible param arrives in the snapshot after WELCOME) could be returned long after it changed. Now `get` uses the cache only while a subscription matching the address keeps it current (one without `epsilon`), and otherwise asks the router. A `get` of an unsubscribed address now costs a round trip; subscribe to addresses you read often. `cached` still returns the last value received.

### A GET ends with its own reply

**Need do nothing.** A client's `get` (JS, Python, Rust) ended with any SNAPSHOT entry for its address, and the router also sends a SNAPSHOT after WELCOME and after each SUBSCRIBE. One of those could answer a GET with a value older than one the client wrote just before asking, and two GETs of one address at once could end each other (in Rust the first failed with "Get cancelled"). Against a 5.0 router, whose WELCOME lists `getid`, a 5.0 client sends each GET with an id that the router returns on its reply, and the GET ends only with that reply. A GET the router refuses (no read scope) now fails at once: JS rejects with "GET /x refused (301): ...", Python raises `RouterError`, Rust returns `ClientError::Other`. Before, it timed out after 5 s. A GET still waiting when the connection drops is asked again after the reconnect. Against a 4.5 router the client behaves as before. A client of your own needs no change: a GET without an id is answered exactly as before. To use ids, see the Get and Snapshot sections of the protocol spec.

### JS callback exceptions

**Need do nothing.** An exception thrown in a JS subscription callback now goes to `onError` callbacks, and other subscriptions still get the value. Before, it stopped the handling of the whole message.

### Rate limit

**Should check** for very chatty clients. Every session, in open mode too, gets a token bucket: 1000 operations per second with a burst of 2000 by default (`--rate-limit`, `--rate-burst`). A BUNDLE counts once per message inside it. Over the limit a client gets one ERROR 429. In 4.x the limit was 30 per second with auth and none without; a 60 Hz controller now works with auth.

### MQTT subscription limit

**Should check** for MQTT clients with very many topic filters. An MQTT connection now holds at most `--max-subscriptions` (default 1000) filters, the limit CLASP sessions already had; past it, SUBACK returns failure for the extra filters. Resubscribing to a filter you hold does not count.

### Write rules and lenses on every write

**Should check** if you use LensVM lenses (`--lenses`) or app-config write rules with MQTT or OSC. A lens now transforms SETs inside a BUNDLE, MQTT PUBLISH and OSC messages as well as a plain SET; before, only a plain SET was transformed. MQTT PUBLISH and OSC messages are now held to the app-config write rules (4.5 applied them to neither), so an MQTT or OSC write a rule refuses is dropped.

### Scheduled bundles are scheduled

**Should check** if you send bundles with a timestamp (`bundle(..., { at })` in JS, `bundle(..., at=)` in Python, `bundle_at` in Rust). 4.5 ignored the timestamp and applied every bundle when it arrived. A 5.0 router holds a bundle whose timestamp is in the future and applies it then, by the router's clock (`client.time()`). A timestamp computed from the local clock instead of `client.time()` can now land seconds early or late, and a bundle more than an hour ahead is refused with ERROR 101. A session may have 256 bundles (about 1 MiB) waiting, past that ERROR 429, and its waiting bundles are dropped when it disconnects. A bundle that may not be written is refused when it arrives (ERROR 403), as before.

### Timelines carry their keyframes

**Should check** if you send or receive timelines. In 4.5 no client put the keyframes on the wire, so every timeline reached subscribers empty (a null value). In 5.0 a Timeline PUBLISH carries them as its value, a map `{keyframes: [{time, value, easing, bezier?}], loop, start_time?, duration?}`, and subscribers get that map. Read it with `timelineFrom(value)` (JS), `timeline_from(value)` (Python) or `TimelineData::from_value(&value)` (Rust, whose decoder also fills `PublishMessage::timeline`). The router still delivers a timeline without playing or storing it; `TimelinePlayer` in `clasp-core` plays one. A 4.5 router forwards the new form unchanged. Keyframe `time` is microseconds.

### Other wire-visible changes

**Need do nothing** in most apps.

- A SET refused by a lock gets ERROR 401 (was 400).
- Only the lock holder can release a lock. A SET with `unlock` from another session is refused with ERROR 401; in 4.5 it overwrote the locked value.
- A lock ends with its session. In 4.5 a client that locked a param and disconnected left it locked until the param expired (an hour by default), and its next session, being a new one, could not unlock it. A client that reconnects must take its locks again.
- A token the router cannot check right now (an entity token while the registry store cannot be read) gets ERROR 503 instead of 300 at HELLO, and an MQTT CONNECT gets "server unavailable". Clients retry a 503; the 5.0 JS and Python clients stop reconnecting on 300. A session whose token cannot be rechecked keeps it until a later pass can.
- A SET inside a BUNDLE that the store refuses (a lock, a revision mismatch, a full store) gets the same ERROR as a SET on its own, with its address; before, nothing was sent. The rest of the bundle still applies, and a client that wants ACKs still gets the bundle's ACK after it.
- Rules (`--rules`, OnChange and OnEvent) now fire for the SETs and PUBLISHes inside a BUNDLE, and a bundled PUBLISH is journaled, as when they are sent on their own; before, a bundle triggered no rule.
- Rules now fire for MQTT PUBLISHes and OSC messages too (as the param writes they become), and their actions reach other pods; before, only CLASP clients' writes triggered rules.
- Gesture subscribers get `move`s during a drag: at most one per gesture every coalescing interval (16 ms), the latest position each time. 4.5 sent a move only once the gesture paused, so input faster than about 60 Hz showed no movement until `end`.
- The `writer` of a param (a session id) is only sent to the session that wrote it.
- A session idle for `--session-timeout` gets a ping and is closed with ERROR 502 if it does not answer. WebSocket stacks answer on their own, so 4.5 clients stay connected.

## Tokens and scopes

Apply when the router runs with authentication.

**Must check:**

- **A session ends with its token.** 4.5 checked a token only at HELLO, so a session stayed open after its token expired or was revoked. A 5.0 router closes a session with ERROR 302 when its token expires, and every `--token-recheck` seconds (default 15) checks each session's token again: a revoked or unknown token closes the session with ERROR 300 (after two checks in a row), and a token whose scopes changed closes it with ERROR 301 so the client reconnects with the new scopes. MQTT connections end the same way. With the relay's default `--token-ttl` of 24 hours, a page or device connected longer than its token is disconnected; the 5.0 JS and Python clients then try once, are refused, report `CLASP error 302` to their error callback and stop. Get a new token (log in again, or use a longer-lived token for devices) and connect again.
- **MQTT clients need a token.** A 4.5 relay served MQTT without authentication even with `--auth-port`, and any MQTT client could read and write every topic. On a 5.0 relay that requires tokens, an MQTT client sends its token as the CONNECT password; SUBSCRIBE needs a read scope (failure return code otherwise) and PUBLISH a write scope (dropped otherwise, still acknowledged at QoS 1). Devices that cannot be given a token can be let in without a password: `--mqtt-anonymous-scopes "read:/mqtt/sensors/**,write:/mqtt/sensors/**"` holds them to those scopes, and `--allow-anonymous-mqtt` alone gives them the MQTT namespace, as 4.5 did. See also [MQTT on an authenticated relay without TLS](#relay-operators).
- **GET needs a `read` or `admin` scope.** A `write` scope no longer allows GET, and a write-only token no longer receives values at connect.
- **A subscription must fit inside a read scope.** A `read:/public/*` token can no longer SUBSCRIBE to `/public/**`; it gets ERROR 301 (MQTT: failed SUBACK). Tokens whose scopes covered their subscriptions see no change.
- **The snapshot at connect** holds only what the token may read (it held everything before).
- **ANNOUNCE** needs a scope that may write the announced address; **QUERY** returns only readable definitions.
- **Capability tokens delegated with 4.5** fail verification: their proof links lack the fields 5.0 needs to check each link's signature. Delegate them again with the 5.0 CLI, where `clasp token cap delegate --key` is the delegator's own key (the one the parent was granted to); `clasp token cap inspect` marks links to reissue. A 4.5 root token still verifies unless it names an audience: a token with an audience is now a grant to that key, which its holder delegates from, and a relay refuses it when presented.
- **Capability tokens without a subject** are refused on any path an app-config write rule covers, since the rules decide by subject. Create root tokens with `clasp token cap create --subject <id>`.
- **Capability tokens** delegated with a `**` in the middle of the parent scope (`write:/a/**/b` delegating `write:/a/x/c`) fail verification. Issue them again within the parent scope.
- **Capability tokens** whose parent scope has the pattern `**` without a leading `/` (`write:**`, which grants nothing on a router) no longer delegate anything; use `write:/**`. `clasp token cap create` and `clasp token cap delegate` refuse a scope with a CLASP action that a router would refuse (`read:lights`); custom actions (`deploy:prod`) are still accepted.
- **Entity tokens** (`ent_`) now expire after 30 days by default (`--entity-token-max-age`). Devices with older tokens must mint new ones with `clasp token entity mint`.
- **Signed `rtk_` tokens** without an expiry are invalid. With `--token-audience`, the relay accepts only tokens naming it.

**Need do nothing:** an `admin` scope can now SUBSCRIBE (only `read` could before).

## E2E encryption (wire v2)

**Must upgrade every peer together.** `clasp-crypto` 5.0 and `@clasp-to/crypto` 5.0 refuse v1 envelopes and key exchange messages, and v1 peers cannot read v2.

What changes for your code:

- Each identity has a persisted signing key (kept by your `KeyStore`). Announcements and key exchange messages are signed; TOFU pins the identity key, so pins from 4.x are not reused and every peer is seen as new once.
- Envelopes are `{_e2e: 1, v: 2, from, ct, iv}` and are bound to the address and sender: `encrypt(address, value)`, `decrypt(address, envelope)`.
- Password-gated sessions take the shared secret as `passwordHash` in the session config. Nothing derived from it is published; each message carries an HMAC proof instead.
- Rust: `request_group_key` is async; `CryptoClient::try_decrypt` takes the address. The Rust `CryptoClient` now sends maps, as JS does, so Rust and JS peers can read each other.
- Key files written by `FileSystemKeyStore` are now 0600 (directories 0700).
- New in JS: `onGroupKey` in the session config is called when a key from a peer arrives.

## Relay operators

Flags and defaults of `clasp-relay` 5.0. A relay started with 4.x flags starts; the options it reads the 4.5 way are in [step 3](#3-check-your-flags), each with a warning in the log.

**Must change:**

| 4.x | 5.0 |
|---|---|
| Entity registry, journal API, `/auth/revoke` on the auth port | Only on the new `--admin-port`, bound to `--admin-host` (default 127.0.0.1). `/api/trust-anchors` stays public. |
| Health and metrics on `--host` (0.0.0.0) | On `--health-host` and `--metrics-host`, default 127.0.0.1. A probe from another container or Kubernetes needs `--health-host 0.0.0.0`. |
| MQTT clients of an authenticated relay got in without a token, with full access | Need a token as the MQTT password, and are held to its scopes, unless the relay is given `--allow-anonymous-mqtt` or `--mqtt-anonymous-scopes`. |
| Rendezvous on by default on 7340 | Off unless `--rendezvous-port`. Unregister and refresh need the `secret` returned at registration; with auth, register and discover need a token. |
| Federation leaf token with read scopes | Also needs `federation:<pattern>` scopes for its namespaces (or admin). |
| `POST /api/entities/{id}/token` | Removed. Mint offline with `clasp token entity mint --key`. |
| `--rules` file as a bare array | Still loads; the documented `{"rules": [...]}` format now loads too. An empty rule id is refused, as in 4.5. |

**Should set:**

- `--trusted-proxy <CIDR>` when the relay is behind Caddy, nginx or a load balancer. Without it, auth rate limits count every client as the proxy.
- `--max-params` and `--max-state-bytes` if you hold more than 100,000 params or 256 MiB of state.
- `--journal-max-entries` if you want a different journal size than the 1,000,000 default (0 for no limit).

**Damaged snapshot:** a `--persist` file that does not parse is renamed to `<file>.corrupt-<unix seconds>` and the relay starts with no params from it. 4.5 logged a warning and then overwrote the file. A file that cannot be read at all now stops the relay.

**Usernames:** registering a name that differs from an existing one only in ASCII case (`Alice` when `alice` exists) gets 409. Existing accounts are kept, and login still needs the exact name.

**Guests:** the relay now chooses every guest id and returns a `guest_secret`. A returning guest sends both. A client that made up its own id gets a new one once. The SDK's `guest()` never sent an id and needs no change.

**New and optional:** `POST /auth/logout`, `POST /auth/revoke` (admin port), `--no-guest`, `--no-register`, `--token-audience`, `--entity-token-max-age`, `--mqtt-tls` (MQTT over TLS with `--cert` and `--key`), `--allow-anonymous-mqtt` and `--mqtt-anonymous-scopes` (MQTT clients without a password).

**Logs:** a slow client no longer writes one warning per dropped message. It gets one warning per notification window (`Session ... is not keeping up: N messages dropped in the last 10 seconds`), and the single drops are at debug. If you alerted on the old `Dropping ... message` warning, alert on the `clasp_signal_drops_total` metric instead. A write to a client that has already disconnected is logged at debug, not error.

**Connection logs:** connecting, session creation and disconnecting are logged at `debug`, not `info` ("WebSocket client connected from", "New connection from", "Session created", "Client ... disconnected", "Removing session", "Plain HTTP probe", "Transport error from", and the MQTT and OSC equivalents). A tool that counted connections from the log needs `RUST_LOG=info,clasp_router=debug`, or better, the `clasp_sessions_active` metric. Log lines now go out through a bounded queue: when whatever reads the relay's output falls behind, lines are dropped and the relay warns how many, instead of the relay stalling.

**Metrics:** `/metrics` exports histograms with buckets instead of as summaries. A query on `clasp_message_latency_seconds{quantile="0.99"}` (or on `clasp_broadcast_fanout`) finds nothing now; use `histogram_quantile(0.99, sum by (le) (rate(clasp_message_latency_seconds_bucket[5m])))`, which also works across pods. New: handshakes, bytes and frames in and out, deliveries by path, coalescing, queue depths, and bus and state-sync counters. All names are in [Metrics](metrics.md).

## Rust API

**Must change:** depend on `5.0` and build with Rust 1.89 or newer. Then fix what the compiler reports. The common cases:

- New enum variants: `Message::Logged`, `MessageType::Logged`, `Action::Federation`, `CapError::InvalidScope`, `ValidationResult::Unavailable`. Exhaustive `match`es need an arm. A `TokenValidator` backed by a store should return `Unavailable` when the store cannot be read, so the client is told to retry rather than that its token is invalid.
- New struct fields: `SubscribeOptions.resume`, `GetMessage.correlation_id` and `SnapshotMessage.correlation_id` (`None` keeps the 4.5 encoding), `WebSocketConfig` (`max_frame_size`, `handshake_timeout`, `max_pending_handshakes`, `max_queued_bytes`, `max_reliable_bytes`, `write_timeout`), `StateStoreConfig.max_bytes`, `RouterConfig.rate_limit_burst`, `OscServerConfig` session caps, `EntityTokenPayload.aud`, caps token fields. Struct literals need `..Default::default()` or the new fields.
- `clasp-router`: `Router::shared_state()` returns the `Arc<RouterState>` alone (it was a tuple with the session map and subscription manager). `MqttServerAdapter::new` and `OscServerAdapter::new` are no longer public; serve MQTT and OSC through `Router::serve_all` with `MultiProtocolConfig`, which also applies the router's snapshot filter to them. After `Router::stop()`, `Router::wait_stopped(timeout)` waits for the background tasks to finish their last work. `Session::send`, `try_send` and `send_message` are gone; send through `Router::deliverer()`. `execute_rule_actions` takes `(actions, &Deliverer)`. `SnapshotFilter` now filters every delivery (new defaulted `classify`). `Session::check_rate_limit` is `take_rate`. `GestureRegistry::process` takes the session; `flush_stale` takes every pending move and is meant to be called once every `flush_interval()`. Code that builds routers with `with_pod_id` must keep ids unique per process.
- `clasp-relay`: `TokenSigner::issue` and `AuthState::with_token_lifetime` take a `Duration`; `start_health_server` is `health_router`. `RelayConfig` converts from `Cli` with `TryFrom` (was `From`), which fails rather than panics when `--app-config` cannot be read or parsed. `server::run` returns an error when a journal, registry or auth database cannot be opened (it panicked), and installs aws-lc-rs as the rustls provider if none is installed.
- `RendezvousClient`: register and discover return an error on refusal; `with_token` for authenticated relays.
- `RendezvousServer::serve` now bounds each connection: `RendezvousConfig` has `header_read_timeout` (10 s from connecting to the end of the headers) and `request_timeout` (30 s, then 408), each connection carries one request, and a connection is closed `header_read_timeout` plus twice `request_timeout` after it was accepted (a client that does not read its answer cannot hold it). Struct literals need `..Default::default()`. Code that serves `RendezvousServer::router()` itself is unchanged and must bound connections itself, as the relay does.
- `Clasp::close()` now closes the socket (it left the session open before), after writing what `set`, `emit` and the rest had queued, waiting up to 2 s. 4.5 dropped up to the last 100 queued messages, so a program that set a value and then closed could leave the router with an older one.
- `clasp-client` adds `Clasp::subscribe_with(pattern, SubscribeLimits, callback)` for the `max_rate` and `epsilon` options (no change needed).
- `clasp-client` adds `Clasp::server()`, the router's WELCOME as a `ServerInfo` (`name`, `version`, `features`, `has(feature)`) (no change needed).
- `clasp-client`: a token the router refuses (ERROR 300 or 302 in answer to HELLO) fails `connect()` with the new `ClientError::TokenRefused { code, message }` (it was `ConnectionFailed` with the close reason), and stops the reconnect loop, which retried it up to 10 times. Exhaustive `match`es on `ClientError` need an arm.
- `clasp-client` (`p2p`): `send_p2p` with no direct link (PreferP2P before a link is up, or ServerOnly) now sends the data through the router as a signal to the peer, which raises `P2PEvent::Data` with `reliable: true`; 4.5 returned `SendResult::Relay` and sent nothing. `auto_fallback` governs only a failed direct send. `P2PEvent::Connected` now comes once per link (it came twice).
- `clasp` CLI: `clasp entity` takes `--token` (or `CLASP_ADMIN_TOKEN`), which the relay's admin API always required, so 4.5's `entity` commands were refused. `clasp entity create` takes `--key <FILE>` or `--public-key <HEX>` and sends the fields the relay reads.
- `clasp-core`: `Value` converts from `serde_json::Value`, `Vec<T>` and `HashMap<String, T>`, so `client.set("/light", json!({"r": 255}))` works (no change needed).
- `clasp-transport`'s `quic` feature and `clasp-router`'s `mqtts` feature build rustls with aws-lc-rs instead of ring, for post-quantum key exchange. Code that used `rustls::crypto::ring` only because these features turned it on must enable rustls's `ring` feature itself.
- The `webrtc` feature of `clasp-transport` (and `p2p` of `clasp-client`) uses webrtc 0.14 (was 0.10); the CLASP API is the same. `WebRtcTransport::send_reliable` and `send_unreliable` futures are now `Send`. Creating a `WebRtcTransport` installs aws-lc-rs as the process default rustls crypto provider if none is installed; install your own first to choose another. `on_ice_candidate` now also gets the candidates gathered before it was set (they were lost).
- A program that builds rustls configs without naming a provider while both rustls providers are compiled in (for example `clasp-bus`'s NATS bus over TLS together with `clasp-transport`'s default `quic`) must install one first, or rustls panics: call `clasp_transport::install_crypto_provider()` at startup, as the relay does.
- `SqliteJournal` is `Clone`; SQLite journal and registry work runs on the blocking pool (no API change).
- `clasp-transport` and `clasp-bridge` use tokio-tungstenite 0.30 (was 0.21). `TransportError` converts from tungstenite 0.30's `Error`, so code that turned its own tungstenite 0.21 errors into a `TransportError` with `?` must move to 0.30 too.
- A connection accepted by `WebSocketServer` has no reader task: its receiver reads the socket when you call `recv()`. Nothing changes for code that keeps calling `recv()`, which it already had to, since a full channel stopped the reader too.
- `StateBackend` has a new method `release_lock(address, holder)` with a default that releases nothing, so implementors need no change; a backend that keeps locks should implement it, or a session's locks outlive it. `RouterState::release_lock` is new.
- `TransportSender` has a new method `queued()` with a default (`None`), so implementors need no change; the WebSocket and QUIC senders report their queue. `clasp-transport` has a `metrics` feature (handshake metrics), which `clasp-router`'s `metrics` feature turns on.
- `OutboundQueue` (the per-connection queue in `clasp-transport`) never drops a reliable message or a `DropNewest` one to make room: a full queue drops the oldest `Coalesce` or `DropOldest` message instead, and rejects the new one (`PushOutcome::Rejected`) when reliable messages and `DropNewest` ones fill it on their own. A `Coalesce` push no longer replaces a value queued before the last reliable message; it queues behind it. `push_unbounded`'s key is no longer used.
- Code that brings param writes into a router from elsewhere (as the relay's federation leaf does) should call the new `Deliverer::write(address, value, writer, revision)`, which applies and delivers in order with every other write to the address. Applying with `RouterState::set` and then calling `Deliverer::deliver` still works, but a subscriber can then end on an older value when a local client writes the same param at the same moment.

## JavaScript and TypeScript

- `@clasp-to/core` 4.4.0: **need do nothing**, unless you `switch` exhaustively over the `Message` union with a `never` check; it gained `LOGGED`.
- `@clasp-to/core` 4.4.0, **should check** if you use reconnect with a token: when the relay refuses the token (ERROR 300 or 302 before WELCOME, as after a relay restart forgot it, or a revocation), the client stops reconnecting, `connect()` rejects with `CLASP error 300: ...` and `onError` gets the same error. 4.3 retried the refused token up to 10 times. Get a new token and connect again. Also note `onReconnect` fires for each reconnect attempt, not on success; use `onConnect` to learn you are connected again.
- `@clasp-to/core` 4.4.0: **need do nothing.** `client.server` holds the router's WELCOME (`name`, `version`, `features`); check `features.includes('resume')` before relying on resumable subscriptions. A callback's `meta` now also comes with a live SET (`address`, `value`, `revision`); before, only snapshot values had it.
- `@clasp-to/core` 4.4.0: **need do nothing.** A GET ends with its own reply and a refused GET rejects at once; see [A GET ends with its own reply](#a-get-ends-with-its-own-reply). `GetMessage` and `SnapshotMessage` gained an optional `correlationId`.
- `@clasp-to/core` 4.4.0: **need do nothing.** After a reconnect a subscription is sent again with its `maxRate` and `epsilon`; before, it came back without them, so the router sent every update.
- `@clasp-to/core` 4.4.0: **need do nothing.** When `ClaspBuilder.connect()` (and so the SDK's `connect` helpers) fails, it closes the client it made. Before, that client, which the caller never got, went on reconnecting in the background.
- `@clasp-to/core` 4.4.0: **should check** if you handle a failed `connect()` yourself. With `reconnect` on, a client made with `new Clasp()` now keeps trying after a refused connection, the first one included, and on Node too, where it used to give up after one attempt. Call `close()` to stop it.
- `@clasp-to/core` 4.4.0: **need do nothing.** `set()` takes `lock`, `unlock` and `revision`. The package no longer has a `browser` export, which loaded as an empty module from esm.sh; the script-tag file is still at `dist/index.global.js`.
- `@clasp-to/crypto` 5.0.0: **must upgrade all peers together.** See [E2E](#e2e-encryption-wire-v2).
- `@clasp-to/core` 4.4.0: **should check** if you build PUBLISH messages by hand: `PublishMessage`'s `keyframes` and `loop` were never sent and are deprecated. A timeline is the `value`; see [Timelines](#timelines-carry-their-keyframes). `timeline()` takes a `duration` option, and keyframes take `easing: 'cubic-bezier'` with `bezier`. It also takes the whole timeline as one object, `timeline(address, { keyframes, loop, startTime, duration })`; 4.3 accepted that call shape without sending the keyframes, and 4.4.0 sends them. `disconnect()` is new, the same as `close()`. `gesture(address, { id, phase, ...payload })` sends the id, phase and payload; before, that call sent a gesture with neither id nor phase.
- `@clasp-to/sdk` 5.0.0: **should check** `RelayBuilder`. `journal()` takes only a path. The log level goes in `RUST_LOG` (use `toEnvVars()`; `toCommand()` and compose output set it for you). New `noGuest()`, `noRegister()`, `healthHost()`, `mqtt(port, { allowPlaintext, tls })`, `osc(port, { allowUnauthenticated })`. `discover()` now works against the relay's rendezvous server and takes `tag` and `token`.
- `@clasp-to/crypto` and `@clasp-to/sdk` 5.0.0: **must check** if you relied on encryption. `CryptoClient.set()` and `emit()` sent plaintext when no session covered the address, or when its group key had not arrived. They now reject. `allowPlaintext: true` allows plaintext outside a session; a session without a key always rejects. In the SDK, `encrypted: true` sends only inside a room made with `room()`, and streams, gestures, timelines and bundles throw there because they are never encrypted. **Treat data sent with `encrypted: true` on 4.x as possibly sent in the clear.**
- `@clasp-to/sdk` 5.0.0: **must change** if you use devices. `register()` takes `{ username, password, userId?, guestSecret? }` and `guest()` takes no `scopes`, because the relay decides them. Removed, because no relay ever answered them: `Device.createChild`, `provision`, `provisionBatch`, `children`, `revoke`, and the types `CredentialBundle`, `ProvisionOptions`, `Credentials`, `ChildDeviceOptions`. New: `Device.logout()` and `Device.guestSecret`.
- `@clasp-to/sdk` 5.0.0: **must change** if you use `RegistryClient`. `create()` takes `{ name, publicKey, type?, ... }`, an `Entity` has `entity_type` and `status`, and `updateStatus()` and `delete()` return nothing.
- `@clasp-to/sdk` 5.0.0: **should check** `RelayBuilder.tls()`: it also serves `wss://` on the WebSocket port (`{ websocket: false }` keeps the old behavior). `toKubernetes()` passes flags, because the relay does not read the `CLASP_*` variables it used to write.
- `@clasp-to/core`, `crypto`, `sdk` and `relay` need Node.js 22 or later, or the `ws` package as a global `WebSocket` on 20.

## Python

`clasp-to` 4.3.0 (4.2.0 is the last release on PyPI).

- **Should check** if you read router errors from the console: 4.2 printed each ERROR the router sent to stdout and told the app nothing. They now go to `on_error` callbacks as `RouterError` (`code`, `address`), and to the `clasp.client` logger at warning level when there is no callback.
- **Should check** your `bundle()` calls: an entry that is neither `{"set": [address, value]}` nor `{"emit": [address, payload]}` now raises `ValueError`. 4.2 dropped such entries without a word and sent the rest, often an empty bundle.
- **Should check** if you catch connection errors by message: a token the router refuses (ERROR 300, or 302 when it has expired) now raises `TokenRefusedError`, a `ClaspError` with the `code`, instead of `ClaspError("Connection failed: ...")`, and stops the reconnect. Code that catches `ClaspError` still catches it.
- **Need do nothing.** After a drop the client keeps trying to reconnect, with a growing delay, up to `max_reconnect_attempts` (default 10, 0 for no limit); 4.2 made one attempt and then stayed disconnected. After a reconnect it subscribes again, which 4.2 did not.
- **Need do nothing.** Lists and maps compare by type at every depth (`[1]` and `[1.0]` differ).
- **Need do nothing.** An `async def` callback is now awaited (4.2 never ran it), `run()` connects before it handles messages (4.2 never connected), you can subscribe before `connect()` outside asyncio, and `max_rate` works as a keyword as well as `maxRate`.
- **Need do nothing.** A GET ends with its own reply, and one the router refuses raises `RouterError` at once instead of `ClaspError("Get timeout")` after the timeout; see [A GET ends with its own reply](#a-get-ends-with-its-own-reply). `RouterError` is a `ClaspError`, so code that catches `ClaspError` still catches it.
- New: resumable subscriptions (`subscribe_resumable`) and LOGGED events, `NotFoundError` for a GET miss, no ACK per SET, `client.server` (the router's WELCOME as a `ServerInfo`).

## Arduino and embedded

Neither was tested on real boards for 5.0: the examples compile for ESP32, ESP8266, Pico W and Mega, and the library was tested on a computer against a real router.

Arduino library 1.2.0:

- **Must change** a forward declaration `class ClaspClient;`: `ClaspClient` is now a typedef. Include `Clasp.h` instead.
- **Must change** code that copies a client. Pass it by reference.
- **Should check** buffer size defines: they now work when they come before the include, and a packet size under 96 does not compile.
- **Should check** patterns: one of 64 or more characters is refused.
- **Need do nothing:** after a reconnect, `connect()` sends the subscriptions again. Subscribing twice to the same pattern returns true and does not add a second one.

`clasp-embedded` 5.0.0:

- **Must change** `encode_subscribe` and `encode_subscribe_frame`: they take an `id: u32` after the buffer. Every subscription used to be sent with id 0.
- **Must change** matches on `Message::Set`: its `value` is a `ValueRef`, which can also hold strings, bytes and nested values. The encoders take anything that converts to one, so `Value`, `&Value` and `&str` all work.
- **Should check** the result of an encoder: 0, or an empty slice from `prepare_*`, means the message did not fit.

## Bridges

**Must check:**

- **HTTP bridge** (`clasp http`, `clasp bridge -b http`, the Bridge app): listens on 127.0.0.1:3000 by default (was 0.0.0.0), takes a bearer token, refuses a non-loopback address without one unless `allow_unauthenticated`, and answers CORS only for listed origins (`--cors-origin`, `*` for any). `clasp http --cors` is gone.
- **`clasp bridge`** binds the WebSocket and HTTP bridges to 127.0.0.1; pass `-a 0.0.0.0:PORT` for other hosts.
- **sACN** channels move by one in both directions (the DMX start code is now handled per the standard). If you offset channels to compensate, remove the offset.

**Should check:**

- An option of the wrong type in the bridge factory is an error naming it (4.x used the default silently).
- MQTT `mqtts://`, `ssl://` and `tls://` connect over TLS; `ws://` and `wss://` are an error.
- Art-Net and DMX round floats instead of truncating.
- Bridge app: connections now send. A value set under a connection's namespace goes out to the device, where 4.x only received. Check connections you do not want to send from. OSC and Art-Net send only once their new Output Address is filled in.
- Bridge app: a connection uses only the router chosen in its form, local or remote (**+ REMOTE**, with a token if it needs one). 4.x used the first running local router without saying so. If a saved connection has no router and you have several, the app asks you to choose.
- Bridge app: direct links never forwarded anything and are gone. Saved links and those in old config files become connections and signal routes. A route that needs a channel or controller number starts turned off: open it and fill that in.
- Bridge app: presets changed. Apply them again instead of keeping connections made from the 4.x ones.
- Bridge app: sACN, Art-Net and MIDI connections now use their saved form values (some were ignored before).
- Every bridge takes a `namespace` option (the Bridge app's advanced Namespace field, now sent): its signals move from `/artnet/...`, `/dmx/...` and so on to that namespace. Saved app connections with a Namespace filled in start using it; clear the field (or leave `/` alone in it) to keep the default. A namespace with wildcards or empty segments is refused.
- Art-Net with `subnet` (or `net`) set, as the Bridge app always sends: `universe` is the universe within the subnet (0 to 15) and the bridge listens to that port address. Before, the subnet was ignored and the universe alone was the port address, so a connection with subnet 1 and universe 2 listened to universe 2 instead of 0x12. `universe` without `subnet` or `net` is still the whole port address.
- Bridge app Socket.IO connections send their Namespace as the Socket.IO namespace (it was ignored, so `/` was always used).

## Clusters

Running several relay pods on a NATS bus (`--nats-url`) is new in 5.0; 4.5 had no cluster mode, so there is nothing to migrate. These are the ways a cluster behaves differently from a single relay, which matter when you move an app from one to the other. The full guide is [Cluster deployment](../deployment/cluster.md).

- **NATS permissions.** If your NATS server has per-subject permissions, allow publish and subscribe on `clasp-state.>`, or late-joiner state sync is off (the cluster still carries live signals). With `--state-backend kv`, add the KV permissions too. The shipped `deploy/relay/config/nats-cluster.conf` has both. `--nats-url` accepts a comma-separated list, and the relay retries the connection for 60 s at startup.
- **Empty snapshot after WELCOME.** With `--nats-url` the relay sends an empty snapshot after WELCOME (`--welcome-snapshot empty`), so a client that reads values it never subscribed to with `cached` (JS, Rust) right after connecting gets them only through a subscription or a `get`. Pass `--welcome-snapshot full` to send everything readable, as a single relay does. In Rust, `Router::with_welcome_snapshot(WelcomeSnapshot::Empty)`.
- **Tokens must work on every pod.** Tokens from the auth endpoints are known only to the pod that issued them unless every pod has the same `--token-signing-key`; without it a client that reconnects to another pod is refused with ERROR 300, and the 5.0 JS and Python clients stop reconnecting on that. The relay logs a warning at startup for `--auth-port` without `--token-signing-key` in a cluster (see [CPSK tokens are per pod](../deployment/cluster.md)).
- **Session ids** end in a token of the pod's id (`<uuid>.<16 hex digits>`). Treat session ids as opaque strings. P2P signals cross pods with NATS alone; `--redis-url` is optional and only adds a 404 for a session on a crashed pod.
- **State.** By default each pod holds params in memory and a new pod asks the others for them (late-joiner sync, answered by the pod that minted each value; pods publish a liveness beat on `clasp-state.alive` every 3 s). With `--state-backend kv` (NATS 2.11+) params live in JetStream key-value buckets, survive every pod restarting, and a GET answers the newest value on any pod. A kv pod drops from memory, after `--param-cache-keep` seconds (default 30), the params no subscriber on it needs, so rules and `--welcome-snapshot full` on that pod see only the params its subscribers watch and those set or read in lately.
- **What crosses pods:** CLASP, MQTT and OSC writes, and the actions of the rules they trigger.
- **Locks and expected revisions** are checked on the pod the writer is on. With `--state-backend kv`, `--strict-params PATTERN` makes them hold across pods for matching addresses, at the cost of two NATS round trips per write and ERROR 501 while NATS does not answer. Nothing changes for an app that does not use it; one that does should handle ERROR 501 on those addresses (retry later).
- **Event replay** in a cluster: each pod reads from the stream only the namespaces its subscriptions can match. The first SUBSCRIBE on a pod in a logged namespace it does not read yet waits a few milliseconds for it; MQTT, OSC and federation subscriptions do not wait and can miss the logged events of those milliseconds. In Rust, `EventLog::last_seq` on a pod no longer moves with events in namespaces it does not read.
- **After a NATS outage** a pod sends the latest value of each param its clients set meanwhile, events and other publishes no older than `--nats-max-event-age` seconds (default 5), and no stream samples or gesture starts and moves; before, it sent everything in order, up to a minute late, and once 8 MiB were waiting it kept the oldest. In Rust, `NatsSignalBus::set_max_event_age` and `stale_publishes`, `BusHealth::stale_publishes` (a new field: a `BusHealth` built with a struct literal needs it, or `..Default::default()`), and the metric `clasp_bus_stale_publishes_total`. `NatsSignalBus` sets the NATS client's command buffer to 256 (`client_capacity`, replacing one on the options you pass).
- **Slow pods.** `NatsSignalBus` subscribes with a 4096-message buffer per subscription and replaces any `subscription_capacity` in the `ConnectOptions` you pass it. A pod that falls that far behind drops signals and counts them in `clasp_bus_slow_consumer_events_total` instead of working through a backlog minutes old.

## Deployment

**Must check:**

- Relay images run as uid and gid **999**. Volumes made by older images may be owned by another uid: `chown -R 999:999` the data directory.
- Marketplace and droplet files pin `clasp-relay:5.0.0` and fetch setup files from the `v5.0.0` tag. `docker compose pull` no longer moves them to a new release: change the tag. 4.5 files run `:latest`; pin them before 5.0 is released ([step 1](#upgrade-a-relay-step-by-step)).
- Their compose files use a network with the fixed subnet 172.29.0.0/24. Run `docker compose down` with the old file before you start the new one.
- The Bridge app is on Electron 43 and needs macOS 12 or newer.
- The Bridge app loads its page from `app://bridge` instead of `file://`, and on its first start copies the settings 4.x saved (servers, bridges, mappings, rules, tokens) to it. Going back to 4.x afterwards shows the settings as they were at the upgrade: what you change in 5.0 stays in 5.0.

**Need do nothing:** lockfiles are committed and builds use `--locked`; images, actions and releases are pinned and signed.

**Can use:** `--ws-tls` serves `wss://` from the relay itself with `--cert` and `--key`, no reverse proxy in front. A renewed certificate is picked up within a minute without a restart, and a plain HTTP probe on the port still gets 200. An HTTPS probe gets an empty reply: point load balancers at `--health-port`. Per idle connection it costs about 9 KB of memory, against 110 to 230 KB through Caddy, so a relay behind Caddy that runs out of memory before CPU holds far more clients this way. Caddy and load balancers keep working as before.

**Can use:** `--max-queued-bytes` raises the 1 MiB of droppable messages queued for one WebSocket client before its drop policy applies. A client subscribed to many publishers takes bursts that can fill the default (0.05% of events refused at 25,000 a second in a test); raise it for such a relay, together with `--max-queued-messages` (256 by default), which small messages fill first. An MQTT server with a `--mqtt-namespace` other than `/mqtt` now delivers to its MQTT subscribers (their topics carried the namespace before, so nothing matched).

## Chat reference app

If you run the chat app (`apps/chat` with `deploy/relay/config/chat.json`):

- **Must deploy the app and `chat.json` together.** Room encryption moved to `@clasp-to/crypto` wire v2 on `/chat/room/{id}/_e2e/...`; the old `/crypto/` scopes are gone from `chat.json`. 4.x and 5.0 chat clients cannot share an encrypted room.
- **Encrypted history from 4.x does not open** in the 5.0 app (the old room keys are not migrated).
- **Password rooms and namespaces:** their meta now carries `passwordSalt` and `passwordCheck` instead of `passwordHash` (namespaces kept theirs at `__auth`). Rooms and namespaces created on 4.x open without a password until their creator sets one again.
- **Room admin works for new rooms only.** The app now writes `creatorId` into each new room's meta, which the `chat.json` rules check before Promote, Demote, rename, visibility and password changes. `chat.json` also refuses a meta write that does not name its writer as `creatorId`; if you keep your own copy, add a `value_field_equals_session` check on `creatorId` to the `/chat/room/{roomId}/meta` rule. Rooms created before keep getting ERROR 403 for these. There is no way yet to repair such a room, because the write rules apply to every token; its creator can make a new room.
- **Kick and ban changed.** Kick now writes `/chat/room/{id}/kicks/{userId}` (scope `write:/chat/room/*/kicks/*`) and the kicked member's app leaves; a ban is enforced by the relay. If you keep your own `chat.json`, copy the kicks rule, the `presence/{userId}` and `typing/{userId}` rules (a banned member may clear these), the `/chat/room/{roomId}/**` write rule with its `state_null` ban check and no `allow_null_write`, the `state_null` (writer not banned) and `segment_not_state_field` pre-checks on bans and kicks, and `unless_set` on the room visibility rule. A relay older than this build refuses a config with these check types.
- In an encrypted room, a message is never sent in the clear; without the room key the app says so and sends nothing.
- If you keep your own copy of `chat.json`, add the `read:/chat/user/*/signingKey` scope and a `"visible": true` snapshot rule for `/chat/user/{userId}/signingKey` ahead of the owner-only `/chat/user/{userId}/**` rule. Without them the 5.0 relay keeps each user's message-signing key from everyone else: no message shows as verified, and the first message from each sender is held 2 seconds while the app waits for the key.

## Fixed with no action needed

Performance, limits and robustness fixes that do not change how a correct app behaves: subscription matching is linear (nested `**` no longer stalls the router), WebSocket and QUIC handshakes run with timeouts, outbound queues are bounded in bytes, `max_sessions` holds under concurrent connects, snapshots split by size (large snapshots were silently dropped), journal recovery restores the newest value of each param, the param store evicts per namespace, gestures are keyed per session, the NATS bus never blocks publishers, MQTT and OSC server hardening (a QoS 1 PUBLISH the store refuses is now acknowledged instead of being resent forever), the WASM client no longer traps when a peer is disconnected while its answer or an ICE candidate is being applied, Argon2 and SQLite work moved off the async runtime, a pattern with an unbalanced `(` (such as `/a/b(/*`) is no longer refused, messages from one publisher reach every subscriber in the order they were sent (with more than 10 subscribers they could arrive swapped), when two clients write the same param at the same moment every subscriber gets both in revision order and ends on the value the router holds (before, a subscriber could end on the older one), and a slow client's full queue no longer loses replies (SNAPSHOT, GET results, ERROR) or events to make room for params and streams, nor gets a newer param value ahead of a snapshot holding an older one, a param written while a new subscription's snapshot is on its way is sent again after it (the subscriber could end on the snapshot's older value), and a federation peer's SET or PUBLISH inside a BUNDLE is held to the namespaces the peer declared, as one sent on its own already was.

## Deprecations

Kept working so that apps and deployments need no change on the day they upgrade, and to be removed in a later major version:

- Addresses and patterns without the leading `/` (see [Addresses and patterns](#addresses-and-patterns)). Nothing is logged.
- Addresses with an empty segment in the middle (`/a//b`). They work on one relay; a cluster keeps them on one pod. Nothing is logged.
- A 4.5 relay command line: the options in [step 3](#3-check-your-flags), each with a warning in the relay's log naming its replacement.
- Two rules with the same id in a `--rules` file: the later one is used, with a warning in the log.
- `PublishMessage`'s `keyframes` and `loop` in JS, marked deprecated (a timeline is the `value`).

Kept for compatibility, not deprecated:

- `--rules` files in the old bare-array form still load.
- `Session::record_drop()` keeps its 4.5 signature (the typed form is `record_drop_of`).
- `SnapshotFilter` keeps its name though it now filters every delivery.
