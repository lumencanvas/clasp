---
title: Limits
description: What CLASP does not do, and how far it has been tested
order: 4
---

# Limits

Read this before you choose CLASP for something important.

## Not for safety

Do not use CLASP for emergency stops, machine guarding, or anything where a late or lost message can hurt someone. It runs on ordinary networks and operating systems, with no timing guarantee.

## Delivery

- Messages to a connected client arrive in order for each sender. When a client reads too slowly, its queue fills and the router drops messages: streams first, then older values of a param that has a newer one. A client that keeps missing events is disconnected with an error, so it knows.
- The QoS levels label a message. The router does not send a message again if a client misses it.
- Params repair themselves: the next value, or the snapshot after a reconnect, brings a client up to date. Events do not. For events a client must not miss, run the relay with [event replay](../core/replay.md) and subscribe with `subscribeResumable`.
- Streams, gestures and timelines are not stored. A client that joins later does not get them.

## State

- Params live in memory. Without `--persist`, a [journal](../server/persistence.md) or a shared [cluster](../deployment/cluster.md) store, a restart loses them.
- A param nobody writes for an hour is removed by default (`--param-ttl`, or `--no-ttl` to keep them). Subscribers are not told when a param expires.
- A message holds at most 65,535 bytes. Send files another way.

## Access control

- A relay started without auth lets anyone who can reach it read and write everything.
- Login and guest tokens (`cpsk_`) are kept in memory. After a restart users log in again. Signed tokens (`rtk_`, with `--token-signing-key`) survive a restart but cannot be revoked.
- A capability token cannot be taken back before it expires. Give them short lifetimes, or remove the trust anchor to refuse all of them.
- With end-to-end encryption the relay cannot read values. It still sees addresses, sizes, timing and who is connected.
- There has been no independent security audit.

## Scale

Tested, with [results](https://github.com/lumencanvas/clasp/tree/main/tools/clasp-bench/results):

| Setup | Tested to |
|-------|-----------|
| One relay, 1 vCPU and 1 GB | 25,000 idle clients; 49,000 deliveries a second to 5,000 clients |
| One relay, 2 vCPU and 4 GB | 245,000 deliveries a second to 5,000 clients |
| Five relays over NATS | 10,000 clients |

Larger setups may work, but nobody has measured them. See [Capacity and Sizing](../deployment/capacity.md).

## Maturity

| Part | State |
|------|-------|
| Relay, router, JavaScript, Python and Rust clients | Tested on every change, against each other and against 4.5 |
| Bridges: OSC, MQTT, HTTP, WebSocket, Art-Net, sACN | Tested in software |
| Bridges: MIDI, USB DMX | Little testing on real devices. Try yours before a show |
| Desktop app | Bridge setup and monitoring. The downloads are not signed |
| Arduino and embedded Rust | Early. Tested on a computer, not on boards |
| Clusters and federation | New in 5.0 in their current form |
