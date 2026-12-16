---
title: Event Replay
description: At-least-once delivery of events across disconnects
order: 8
---

# Event Replay

An Event is delivered to whoever is subscribed when it is published. A subscriber that is offline at that moment never sees it. A relay started with `--replay-pattern` keeps the Events published to matching addresses in a log and numbers them, so a subscriber that comes back can pick up where it left off.

## What you get

For a subscription that asks for it (a resumable subscription):

- **At-least-once delivery across disconnects.** Logged events published while the client was away are sent when it subscribes again with its cursor. In a cluster this works on any relay, not only the one it was connected to.
- **Each event once.** The client keeps the highest sequence it has seen and drops anything at or below it, so the callback is not called twice for one event.
- **One order.** Events arrive in log order, which in a cluster is the same on every relay.
- **Gaps are reported.** If the cursor is older than what the log still holds, the relay sends ERROR 410 before replaying what it has.
- **No silent loss while connected.** A resumable subscriber whose connection cannot keep up is disconnected with ERROR 503 instead of having events dropped, and resumes from its cursor when it reconnects.

Only Events are logged: PUBLISH messages with the `event` signal type (the default) on an address that matches a `--replay-pattern`. Params already give late joiners the current value, and Streams, Gestures and Timelines stay best-effort.

## Turning it on

On a single relay the log is kept in memory:

```bash
clasp-relay --replay-pattern '/chat/**' --replay-pattern '/alerts/**' \
  --replay-max-age 600 --replay-max-bytes 64M
```

With `--nats-url` the log is a JetStream stream that every relay in the cluster appends to and reads, so the same flags give cluster-wide replay. NATS needs JetStream enabled; see [Running a Cluster](../deployment/cluster.md#event-replay).

```bash
clasp-relay --nats-url nats://nats:4222 --replay-pattern '/chat/**'
```

Every relay in a cluster should be started with the same `--replay-pattern` list. See the [Relay CLI reference](../reference/relay-cli.md#event-replay) for all the flags.

## Subscribing with a cursor

A resumable subscription starts from one of three places:

| Start | Meaning |
|---|---|
| none | From now. No replay; the cursor is set from the first event or the catch-up ACK. |
| `0` | Everything the relay still holds. |
| a saved cursor | The events after it. |

**Rust.** The client resubscribes with the cursor after a reconnect, but only once the reconnect loop is running. `.reconnect(true)` (the builder default) alone does not reconnect: wrap the client in an `Arc` and call `start_reconnect_loop()`.

```rust
use std::sync::Arc;
use clasp_client::Clasp;

let client = Arc::new(
    Clasp::builder("ws://localhost:7330")
        .reconnect(true)
        .connect()
        .await?,
);
client.start_reconnect_loop();

let id = client
    .subscribe_resumable("/chat/**", saved_cursor, |value, address| {
        println!("{address}: {value:?}");
    })
    .await?;

// Save it to resume in a later run.
let cursor: Option<u64> = client.cursor(id);
```

**JavaScript.** The client resubscribes with the cursor after a reconnect.

```javascript
const sub = client.subscribeResumable('/chat/**', (value, address) => {
  render(address, value);
}, { after: Number(localStorage.getItem('chat-cursor') ?? 0) });

window.addEventListener('beforeunload', () => {
  localStorage.setItem('chat-cursor', String(sub.cursor() ?? 0));
});
```

**Python.** The client resubscribes with the cursor after a reconnect.

```python
sub = client.subscribe_resumable("/chat/**", on_message, after=saved_cursor)
...
saved_cursor = sub.cursor()
```

A plain subscription to a logged address still gets each event once while connected. The relay sends one frame per session, not per subscription: if any resumable subscription of a session matches the event, the session gets a LOGGED frame and its plain subscriptions to the same address receive that frame too. The Rust, JavaScript and Python clients handle this; a client of your own must hand a LOGGED message to every matching subscription, not only the resumable ones.

## Errors

| Code | When |
|---|---|
| 410 | The cursor is older than the oldest event the relay still holds (or from a log that was reset). The relay then replays what it has. |
| 503 | The relay closed the connection so the client resumes: a resumable subscription fell behind, or the event log could not be read. The message ends in "Reconnect to resume." Reconnect and subscribe with the cursor. |
| 503 | Sent to a publisher in a cluster when the event could not be stored in the log. The event was not delivered. The connection stays open. |

ERROR 503 is not specific to replay. The relay also sends it as a notice when messages to a slow client are being dropped from its outbound queue ("Buffer overflow", the connection stays open), and when it disconnects a client that keeps falling behind on plain Events ("too many events dropped"). Read the message, or whether the connection closes, before treating a 503 as a request to resume.

## Retention and storage

- **In memory (single relay).** Kept for `--replay-max-age` seconds, up to `--replay-max-bytes`, and up to 100,000 events, whichever limit is reached first. The event count limit has no relay flag; with small events it is reached before the byte limit (at 200 events per second it holds about 500 seconds, less than the default `--replay-max-age` of 600). The log is lost when the relay restarts, and a cursor from before the restart gets a 410.
- **JetStream (cluster).** The stream `CLASP_EVENTS` (`--replay-stream`) on file storage, with the same age and size limits, survives relay restarts. The payloads are stored on the NATS server for the retention period. End-to-end encrypted payloads stay opaque.

## Security

- A resumed subscription gets only what the new connection may read: the token's read scope is checked on SUBSCRIBE as for any subscription, and every replayed event must match the subscription's pattern.
- Write rules ran when the event was published; they are not run again on replay.

## Limits

- A client that reconnects is a new session, so its replay can include events it published itself before the disconnect.
- In a cluster a logged event reaches subscribers after a JetStream round trip (low milliseconds), also on the relay it was published on. Addresses that are not logged keep the direct path. Each relay reads only the namespaces (first address segments) its clients subscribe to; the first SUBSCRIBE on a relay in a namespace it does not read yet waits a few milliseconds for it (see [Event replay](../deployment/cluster.md#event-replay)).
- JavaScript cursors are numbers. Sequences stay well below 2^53.

## On the wire

A resumable subscription sets the `resume` option on SUBSCRIBE. Its logged events arrive as LOGGED messages (a sequence followed by the PUBLISH), and an ACK with the log position closes the catch-up. A relay with an event log lists `resume` in WELCOME features. See the [Wire Protocol](../reference/protocol-spec.md#event-replay).
