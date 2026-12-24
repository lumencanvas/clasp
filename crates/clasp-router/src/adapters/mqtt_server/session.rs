//! One MQTT connection's state.

use crate::session::SessionId;
use bytes::Bytes;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Internal MQTT session tracking
pub(super) struct MqttSession {
    /// CLASP session ID
    pub(super) clasp_session_id: SessionId,
    /// MQTT client ID
    pub(super) client_id: String,
    /// Peer address
    #[allow(dead_code)]
    pub(super) peer_addr: SocketAddr,
    /// Active MQTT subscriptions (topic filter -> subscription ID)
    pub(super) mqtt_subscriptions: parking_lot::Mutex<HashMap<String, u32>>,
    /// Next subscription ID
    pub(super) next_sub_id: AtomicU32,
    /// Last activity
    pub(super) last_activity: RwLock<Instant>,
    /// Sender channel to MQTT client. Held so the channel stays open for
    /// the session's lifetime.
    #[allow(dead_code)]
    pub(super) sender: mpsc::Sender<Bytes>,
}

impl MqttSession {
    pub(super) fn new(
        clasp_session_id: SessionId,
        client_id: String,
        peer_addr: SocketAddr,
        sender: mpsc::Sender<Bytes>,
    ) -> Self {
        Self {
            clasp_session_id,
            client_id,
            peer_addr,
            mqtt_subscriptions: parking_lot::Mutex::new(HashMap::new()),
            next_sub_id: AtomicU32::new(1),
            last_activity: RwLock::new(Instant::now()),
            sender,
        }
    }

    pub(super) fn touch(&self) {
        *self.last_activity.write() = Instant::now();
    }

    pub(super) fn idle_duration(&self) -> Duration {
        self.last_activity.read().elapsed()
    }

    pub(super) fn next_subscription_id(&self) -> u32 {
        self.next_sub_id.fetch_add(1, Ordering::Relaxed)
    }
}
