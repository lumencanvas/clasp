//! The router's metrics (feature `metrics`), recorded through these
//! functions so call sites stay one line and a build without the feature
//! compiles them to nothing.
//!
//! Names, beside the older ones recorded in place (`clasp_messages_total`,
//! `clasp_sessions_active`, `clasp_signal_drops_total` and the rest):
//!
//! - `clasp_frames_received_total`, `clasp_bytes_received_total`: CLASP
//!   frames the router handled, and their size.
//! - `clasp_frames_sent_total`, `clasp_bytes_sent_total`: frames queued for
//!   a client, and their size.
//! - `clasp_signal_coalesced_total{type}`: queued params replaced by a newer
//!   value for the same address (not a loss).
//! - `clasp_deliveries_total{path}`: frames queued per delivery path:
//!   `fanout` (SET and PUBLISH to subscribers), `direct` (a frame for one
//!   session from another pod), `logged` (LOGGED events), `reply` (answers
//!   to one client) and `snapshot`.
//! - `clasp_outbound_queued_messages`, `clasp_outbound_queued_bytes`: what
//!   waits in every client's outbound queue, sampled every few seconds;
//!   `clasp_outbound_queue_max_messages` and `_bytes`, the fullest queue.
//! - `clasp_bus_published_total{result}`, `clasp_bus_published_bytes_total`:
//!   signals this pod put on the cross-pod bus.
//! - `clasp_bus_received_total{kind}`: signals from other pods, by kind
//!   (`set`, `publish`, `direct`).
//! - `clasp_state_sync_requests_total{direction}`: late-joiner state
//!   requests `sent` and `answered`.
//! - `clasp_state_sync_params_total{direction}`: params `sent` in answers
//!   and `received` in replies.
//!
//! - `clasp_bus_connected` (1 or 0), `clasp_bus_subjects` (bus subjects
//!   this pod holds), and the counts since the bus connected:
//!   `clasp_bus_reconnects_total`, `clasp_bus_slow_consumer_events_total`
//!   (signals the server dropped because this pod was behind) and
//!   `clasp_bus_dropped_publishes_total` (signals this pod could not hand
//!   to a slow server) and `clasp_bus_stale_publishes_total` (signals held
//!   while the server was away and dropped as stale). Only with a cross-pod
//!   bus.
//!
//! - `clasp_param_kv_total{op, result}`: the param buckets (feature
//!   `nats`): `write` (`stored`, `newer`: the buckets held a newer value,
//!   `error`), `read` (`hit`, `miss`, `error`) and `scan` (`ok`, `error`).
//! - `clasp_param_cache_evictions_total`: params a pod with the buckets
//!   dropped from memory because no subscriber there needs them.
//!
//! The WebSocket server adds `clasp_ws_handshake_seconds`,
//! `clasp_ws_handshakes_total{outcome}` and `clasp_ws_handshakes_pending`.

use clasp_core::SignalType;

/// A frame the router handled, of `bytes` bytes.
#[inline]
pub(crate) fn received(bytes: usize) {
    #[cfg(feature = "metrics")]
    {
        metrics::counter!("clasp_frames_received_total").increment(1);
        metrics::counter!("clasp_bytes_received_total").increment(bytes as u64);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = bytes;
}

/// A frame of `bytes` bytes queued for a client.
#[inline]
pub(crate) fn sent(bytes: usize) {
    #[cfg(feature = "metrics")]
    {
        metrics::counter!("clasp_frames_sent_total").increment(1);
        metrics::counter!("clasp_bytes_sent_total").increment(bytes as u64);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = bytes;
}

/// Frames queued for clients, recorded as `sent` once, when the tally is
/// dropped. A fan-out queues one frame for many sessions; recording each one
/// cost two registry lookups per recipient, about 3% of the relay's CPU in a
/// 1000-subscriber fan-out.
#[derive(Default)]
pub(crate) struct SentTally {
    #[cfg(feature = "metrics")]
    frames: u64,
    #[cfg(feature = "metrics")]
    bytes: u64,
}

impl SentTally {
    /// One more frame of `bytes` bytes.
    #[inline]
    pub(crate) fn add(&mut self, bytes: usize) {
        #[cfg(feature = "metrics")]
        {
            self.frames += 1;
            self.bytes += bytes as u64;
        }
        #[cfg(not(feature = "metrics"))]
        let _ = bytes;
    }
}

#[cfg(feature = "metrics")]
impl Drop for SentTally {
    fn drop(&mut self) {
        if self.frames > 0 {
            metrics::counter!("clasp_frames_sent_total").increment(self.frames);
            metrics::counter!("clasp_bytes_sent_total").increment(self.bytes);
        }
    }
}

/// A queued value replaced by a newer one for the same key.
#[inline]
pub(crate) fn coalesced(signal: SignalType) {
    #[cfg(feature = "metrics")]
    metrics::counter!(
        "clasp_signal_coalesced_total",
        "type" => crate::session::signal_label(signal)
    )
    .increment(1);
    #[cfg(not(feature = "metrics"))]
    let _ = signal;
}

/// Params this pod dropped from memory because the buckets hold them and no
/// subscriber here needs them (see `param_store::sweep`).
#[cfg(feature = "nats")]
#[inline]
pub(crate) fn param_cache_evictions(count: usize) {
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_param_cache_evictions_total").increment(count as u64);
    #[cfg(not(feature = "metrics"))]
    let _ = count;
}

/// One operation on the param buckets.
#[cfg(feature = "nats")]
#[inline]
pub(crate) fn param_kv(op: &'static str, result: &'static str) {
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_param_kv_total", "op" => op, "result" => result).increment(1);
    #[cfg(not(feature = "metrics"))]
    let _ = (op, result);
}

/// `frames` frames queued on delivery path `path`.
#[inline]
pub(crate) fn delivered(path: &'static str, frames: usize) {
    #[cfg(feature = "metrics")]
    if frames > 0 {
        metrics::counter!("clasp_deliveries_total", "path" => path).increment(frames as u64);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = (path, frames);
}

/// A signal put on the bus: whether it went, and its size.
#[inline]
pub(crate) fn bus_published(ok: bool, bytes: usize) {
    #[cfg(feature = "metrics")]
    {
        let result = if ok { "ok" } else { "error" };
        metrics::counter!("clasp_bus_published_total", "result" => result).increment(1);
        if ok {
            metrics::counter!("clasp_bus_published_bytes_total").increment(bytes as u64);
        }
    }
    #[cfg(not(feature = "metrics"))]
    let _ = (ok, bytes);
}

/// A signal from another pod, of `kind` `set`, `publish` or `direct`.
#[inline]
pub(crate) fn bus_received(kind: &'static str) {
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_bus_received_total", "kind" => kind).increment(1);
    #[cfg(not(feature = "metrics"))]
    let _ = kind;
}

/// A late-joiner state request, `sent` or `answered`.
#[inline]
pub(crate) fn state_sync_request(direction: &'static str) {
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_state_sync_requests_total", "direction" => direction).increment(1);
    #[cfg(not(feature = "metrics"))]
    let _ = direction;
}

/// `params` params `sent` in state answers or `received` in replies.
#[inline]
pub(crate) fn state_sync_params(direction: &'static str, params: usize) {
    #[cfg(feature = "metrics")]
    if params > 0 {
        metrics::counter!("clasp_state_sync_params_total", "direction" => direction)
            .increment(params as u64);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = (direction, params);
}

#[cfg(feature = "metrics")]
pub(crate) use queues::watch;

#[cfg(feature = "metrics")]
mod queues {
    use std::sync::{Arc, Weak};
    use std::time::Duration;

    use dashmap::DashMap;
    use tokio::sync::watch;

    use crate::bus_interest::BusInterest;
    use crate::session::{Session, SessionId};

    const EVERY: Duration = Duration::from_secs(5);

    /// Sample every session's outbound queue, and the bus, every few
    /// seconds until the router shuts down or is dropped.
    pub(crate) fn watch(
        sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
        bus: &Arc<BusInterest>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let sessions: Weak<DashMap<SessionId, Arc<Session>>> = Arc::downgrade(sessions);
        let bus: Weak<BusInterest> = Arc::downgrade(bus);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.changed() => return,
                    _ = tokio::time::sleep(EVERY) => {}
                }
                let Some(sessions) = sessions.upgrade() else {
                    return;
                };
                record(&sessions);
                if let Some(bus) = bus.upgrade() {
                    record_bus(&bus);
                }
            }
        });
    }

    fn record(sessions: &DashMap<SessionId, Arc<Session>>) {
        let (mut messages, mut bytes, mut max_messages, mut max_bytes) = (0, 0, 0, 0);
        for entry in sessions.iter() {
            if let Some(q) = entry.value().outbox.queued() {
                messages += q.messages;
                bytes += q.bytes;
                max_messages = max_messages.max(q.messages);
                max_bytes = max_bytes.max(q.bytes);
            }
        }
        metrics::gauge!("clasp_outbound_queued_messages").set(messages as f64);
        metrics::gauge!("clasp_outbound_queued_bytes").set(bytes as f64);
        metrics::gauge!("clasp_outbound_queue_max_messages").set(max_messages as f64);
        metrics::gauge!("clasp_outbound_queue_max_bytes").set(max_bytes as f64);
    }

    fn record_bus(bus: &BusInterest) {
        let Some((health, subjects)) = bus.health() else {
            return;
        };
        metrics::gauge!("clasp_bus_connected").set(if health.connected { 1.0 } else { 0.0 });
        metrics::gauge!("clasp_bus_subjects").set(subjects as f64);
        metrics::counter!("clasp_bus_reconnects_total").absolute(health.reconnects);
        metrics::counter!("clasp_bus_slow_consumer_events_total")
            .absolute(health.slow_consumer_events);
        metrics::counter!("clasp_bus_dropped_publishes_total").absolute(health.dropped_publishes);
        metrics::counter!("clasp_bus_stale_publishes_total").absolute(health.stale_publishes);
        metrics::gauge!("clasp_bus_peers")
            .set(bus.liveness().count(std::time::Instant::now()) as f64);
    }
}
