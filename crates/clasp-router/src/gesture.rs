//! Gesture Move Coalescing
//!
//! Per the CLASP protocol, routers MAY coalesce `move` phases to reduce bandwidth.
//! This module implements a gesture registry that:
//! - Buffers Move phases, only forwarding the most recent
//! - Immediately forwards Start, End, and Cancel phases
//! - Flushes buffered Moves when a non-Move phase arrives or after a timeout
//!
//! A gesture belongs to the session that started it: it is keyed by session,
//! address and gesture id, so two clients using the same address and id do
//! not touch each other's gestures. A session holds at most
//! [`MAX_GESTURES_PER_SESSION`] and the registry [`MAX_GESTURES`]; past
//! either, a new gesture is not coalesced and its moves are forwarded as
//! they come. The router drops a closed session's gestures.
//!
//! # Example
//!
//! ```ignore
//! let registry = GestureRegistry::new(Duration::from_millis(16));
//!
//! // Move phases get buffered
//! registry.process(&session_id, &gesture_move); // -> Buffered
//! registry.process(&session_id, &gesture_move); // -> Buffered (replaces previous)
//!
//! // End phase flushes the buffer
//! registry.process(&session_id, &gesture_end);  // -> Forward([buffered_move, end])
//! ```

use clasp_core::{GesturePhase, PublishMessage, SignalType};
use dashmap::mapref::entry::Entry;
use dashmap::DashMap;
use std::time::{Duration, Instant};
use tracing::debug;

use crate::SessionId;

/// Most gestures one session may have in progress.
pub const MAX_GESTURES_PER_SESSION: usize = 64;

/// Most gestures in progress across all sessions.
pub const MAX_GESTURES: usize = 16_384;

/// Key for tracking active gestures
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct GestureKey {
    /// The session that started the gesture
    pub session: SessionId,
    /// The address this gesture is published to
    pub address: String,
    /// The gesture ID (for multi-touch)
    pub gesture_id: u32,
}

impl GestureKey {
    pub fn new(session: &str, address: &str, gesture_id: u32) -> Self {
        Self {
            session: session.to_string(),
            address: address.to_string(),
            gesture_id,
        }
    }
}

/// Buffered gesture state
#[derive(Debug, Clone)]
struct BufferedGesture {
    /// The most recent Move message (if any)
    pending_move: Option<PublishMessage>,
    /// When this gesture started
    started_at: Instant,
    /// When the last Move was buffered
    last_move_at: Option<Instant>,
}

impl BufferedGesture {
    fn new() -> Self {
        Self {
            pending_move: None,
            started_at: Instant::now(),
            last_move_at: None,
        }
    }
}

/// Result of processing a gesture message
#[derive(Debug)]
pub enum GestureResult {
    /// Forward these messages immediately
    Forward(Vec<PublishMessage>),
    /// Message was buffered, nothing to forward yet
    Buffered,
    /// Not a gesture message, pass through
    PassThrough,
}

/// Gesture registry for move coalescing
pub struct GestureRegistry {
    /// Active gestures indexed by (session, address, gesture_id)
    gestures: DashMap<GestureKey, BufferedGesture>,
    /// Gestures each session has in progress
    per_session: DashMap<SessionId, usize>,
    /// How long to buffer moves before flushing
    flush_interval: Duration,
}

impl Default for GestureRegistry {
    fn default() -> Self {
        Self::new(Duration::from_millis(16))
    }
}

impl GestureRegistry {
    /// Create a new gesture registry with the specified flush interval
    pub fn new(flush_interval: Duration) -> Self {
        Self {
            gestures: DashMap::new(),
            per_session: DashMap::new(),
            flush_interval,
        }
    }

    /// Process a publish message from `session`, returning what should be
    /// forwarded
    pub fn process(&self, session: &str, msg: &PublishMessage) -> GestureResult {
        // Only handle gesture messages
        if msg.signal != Some(SignalType::Gesture) {
            return GestureResult::PassThrough;
        }

        let phase = match msg.phase {
            Some(p) => p,
            None => return GestureResult::PassThrough,
        };

        let gesture_id = msg.id.unwrap_or(0);
        let key = GestureKey::new(session, &msg.address, gesture_id);

        match phase {
            GesturePhase::Start => {
                // Register the gesture (unless past a limit) and forward
                // the Start immediately
                self.start(key);
                debug!("Gesture started: {}:{}", msg.address, gesture_id);
                GestureResult::Forward(vec![msg.clone()])
            }

            GesturePhase::Move => {
                // Buffer the move, replacing any previous
                if let Some(mut entry) = self.gestures.get_mut(&key) {
                    entry.pending_move = Some(msg.clone());
                    entry.last_move_at = Some(Instant::now());
                    GestureResult::Buffered
                } else {
                    // Not registered (late join, or past a limit): forward
                    GestureResult::Forward(vec![msg.clone()])
                }
            }

            GesturePhase::End | GesturePhase::Cancel => {
                // Flush any buffered move, then forward the end/cancel
                let mut to_forward = Vec::with_capacity(2);

                if let Some((key, buffered)) = self.gestures.remove(&key) {
                    self.release(&key.session);
                    if let Some(pending) = buffered.pending_move {
                        to_forward.push(pending);
                    }
                }

                to_forward.push(msg.clone());
                debug!("Gesture {:?}: {}:{}", phase, msg.address, gesture_id);
                GestureResult::Forward(to_forward)
            }
        }
    }

    /// Register `key`, or restart it if already registered. Past a limit
    /// nothing is registered.
    fn start(&self, key: GestureKey) {
        if let Some(mut entry) = self.gestures.get_mut(&key) {
            *entry = BufferedGesture::new();
            return;
        }
        if self.gestures.len() >= MAX_GESTURES {
            return;
        }
        match self.per_session.entry(key.session.clone()) {
            Entry::Occupied(mut held) => {
                if *held.get() >= MAX_GESTURES_PER_SESSION {
                    return;
                }
                *held.get_mut() += 1;
            }
            Entry::Vacant(slot) => {
                slot.insert(1);
            }
        }
        if self
            .gestures
            .insert(key.clone(), BufferedGesture::new())
            .is_some()
        {
            // Started concurrently by the same session: counted once.
            self.release(&key.session);
        }
    }

    /// Count one gesture of `session` as gone.
    fn release(&self, session: &SessionId) {
        if let Entry::Occupied(mut held) = self.per_session.entry(session.clone()) {
            *held.get_mut() -= 1;
            if *held.get() == 0 {
                held.remove();
            }
        }
    }

    /// Flush all gestures that have pending moves older than the flush
    /// interval. Returns each move with the session that sent it.
    pub fn flush_stale(&self) -> Vec<(SessionId, PublishMessage)> {
        let now = Instant::now();
        let mut to_forward = Vec::new();

        for mut entry in self.gestures.iter_mut() {
            if let Some(last_move) = entry.last_move_at {
                if now.duration_since(last_move) >= self.flush_interval {
                    if let Some(pending) = entry.pending_move.take() {
                        to_forward.push((entry.key().session.clone(), pending));
                    }
                    entry.last_move_at = None;
                }
            }
        }

        to_forward
    }

    /// Get count of active gestures
    pub fn active_count(&self) -> usize {
        self.gestures.len()
    }

    /// Gestures `session` has in progress.
    pub fn session_count(&self, session: &str) -> usize {
        self.per_session.get(session).map_or(0, |held| *held)
    }

    /// Remove stale gestures (no activity for extended period), and those
    /// of sessions `open` says are closed. A removed gesture's buffered move
    /// is dropped.
    pub fn retain(&self, max_age: Duration, open: impl Fn(&SessionId) -> bool) {
        let now = Instant::now();
        let mut removed = Vec::new();
        self.gestures.retain(|key, v| {
            let keep = now.duration_since(v.started_at) < max_age && open(&key.session);
            if !keep {
                removed.push(key.session.clone());
            }
            keep
        });
        for session in removed {
            self.release(&session);
        }
    }

    /// Remove stale gestures (no activity for extended period)
    /// This prevents memory leaks from abandoned gestures
    pub fn cleanup_stale(&self, max_age: Duration) {
        self.retain(max_age, |_| true);
    }
}

#[cfg(test)]
mod tests;
