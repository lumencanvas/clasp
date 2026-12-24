---
title: Metrics
description: Prometheus metrics of the CLASP relay and router
order: 13
---

# Metrics

`clasp-relay --metrics-port 9090` serves Prometheus metrics at `/metrics` on `--metrics-host` (default 127.0.0.1). The relay needs the `metrics` feature (in `full`, which the Docker image uses). A Rust program that embeds the router gets the same names from `clasp-router` with its `metrics` feature and any recorder of the `metrics` crate.

Histograms are exported with buckets (`_bucket`, `_sum`, `_count`), so the series of several pods can be summed and a quantile taken with `histogram_quantile`. Durations are in seconds.

## Connections

| Name | Type | Labels | Meaning |
|---|---|---|---|
| `clasp_ws_handshakes_total` | counter | `outcome` | WebSocket connections by how the handshake ended: `upgraded`, `timeout`, `failed`, `tls_failed` (with `--ws-tls`: the TLS handshake failed), `http_probe` (a health check answered with 200), `empty` (a TCP probe that sent nothing). |
| `clasp_ws_handshake_seconds` | histogram | | From TCP accept to a finished WebSocket upgrade. |
| `clasp_ws_handshakes_pending` | gauge | | Handshakes in progress. At the `max_pending_handshakes` cap, new connections wait in the listen backlog. |
| `clasp_sessions_active` | gauge | | Sessions (after HELLO). |
| `clasp_subscriptions_active` | gauge | | Subscriptions held by all sessions. |
| `clasp_token_recheck_closed_total` | counter | `code` | Sessions closed when a periodic token check failed. |
| `clasp_slow_consumer_disconnects_total` | counter | | Sessions closed for dropping too many events. |

## Traffic

| Name | Type | Labels | Meaning |
|---|---|---|---|
| `clasp_messages_total` | counter | `type` | Messages handled, by type (`hello`, `set`, `publish`, ...). |
| `clasp_message_latency_seconds` | histogram | `type` | Time to handle a message, including the queueing of its fan-out. For `hello`, token checks included. |
| `clasp_frames_received_total`, `clasp_bytes_received_total` | counter | | CLASP frames handled and their size (WebSocket framing not counted). |
| `clasp_frames_sent_total`, `clasp_bytes_sent_total` | counter | | Frames queued for clients and their size. |
| `clasp_deliveries_total` | counter | `path` | Frames queued per delivery path: `fanout` (SET and PUBLISH to subscribers, from this pod or another), `direct` (a frame for one session sent by another pod), `logged` (LOGGED events, live and catch-up), `reply` (an answer to one client) and `snapshot`. |
| `clasp_broadcast_fanout` | histogram | | Subscribers matched by one SET or PUBLISH. |
| `clasp_errors_total` | counter | `code` | ERROR messages sent, by protocol code. |

## Outbound queues

Every client has a bounded outbound queue. When it is full, a param replaces its older queued value (coalescing), streams and gestures drop their oldest message, and an event is refused.

| Name | Type | Labels | Meaning |
|---|---|---|---|
| `clasp_signal_drops_total` | counter | `type` | Messages lost to a full outbound queue: a new message rejected, or an older param or stream dropped to make room for a new one. Labeled with the new message's signal type. Replies and events are never dropped to make room. |
| `clasp_signal_coalesced_total` | counter | `type` | Queued params replaced by a newer value for the same address (not a loss). |
| `clasp_outbound_queued_messages`, `clasp_outbound_queued_bytes` | gauge | | What waits in all queues, sampled every 5 seconds. |
| `clasp_outbound_queue_max_messages`, `clasp_outbound_queue_max_bytes` | gauge | | The fullest queue at the last sample. |

A rising `clasp_outbound_queue_max_bytes` with flat totals is one slow client; rising totals mean the relay is not keeping up.

## State

| Name | Type | Labels | Meaning |
|---|---|---|---|
| `clasp_state_params_active` | gauge | | Params held. |

## Cluster

| Name | Type | Labels | Meaning |
|---|---|---|---|
| `clasp_bus_published_total` | counter | `result` | Signals this pod put on the cross-pod bus, `ok` or `error`. |
| `clasp_bus_published_bytes_total` | counter | | Their size. |
| `clasp_bus_received_total` | counter | `kind` | Signals from other pods: `set`, `publish`, `direct`. |
| `clasp_bus_connected` | gauge | | 1 while the pod is connected to NATS, 0 while it is not. Signals published meanwhile may be lost. |
| `clasp_bus_subjects` | gauge | | Bus subjects this pod subscribes to. |
| `clasp_bus_peers` | gauge | | Other pods this pod heard from in the last 10 s (their beats and state-sync traffic). Below the number of pods minus one, some pod is down or cut off from this one. |
| `clasp_bus_reconnects_total` | counter | | Times the pod reconnected to NATS. After each, it fetches the values of every subject it holds again. |
| `clasp_bus_slow_consumer_events_total` | counter | | Times NATS dropped signals for this pod because a subscription buffer (4096 messages) was full: the pod is not keeping up. Alert on any increase. |
| `clasp_bus_dropped_publishes_total` | counter | | Signals this pod dropped instead of publishing, because 8 MiB were already waiting for a slow or unreachable NATS server. |
| `clasp_bus_stale_publishes_total` | counter | | Signals held while this pod was cut off from NATS and dropped instead of sent late: events older than `--nats-max-event-age`, param values replaced by a newer one for the same address, and stream and gesture samples. |
| `clasp_state_sync_requests_total` | counter | `direction` | Late-joiner state requests `sent` by this pod and `answered` for others. |
| `clasp_state_sync_params_total` | counter | `direction` | Params `sent` in answers and `received` in replies. |
| `clasp_direct_delivery_misses_total` | counter | | Direct frames for a session that was not on this pod. |
| `clasp_param_kv_total` | counter | `op`, `result` | With `--state-backend kv`: `write` (`stored`, `newer` when the buckets held a newer value, `error`), `read` (`hit`, `miss`, `error`) and `scan` (`ok`, `error`); with `--strict-params` also `strict` (`stored`, `refused`, `unavailable`) and `lease` (`renewed`, `lost`, `released`, `error`). Errors mean NATS JetStream is unhealthy. |
| `clasp_param_cache_evictions_total` | counter | | With `--state-backend kv`: parameters a pod dropped from memory because no subscriber there needed them (`--param-cache-keep`). The buckets still hold them. |

Suggested alerts are in [Operations](../deployment/operations.md#metrics-and-alerts).
