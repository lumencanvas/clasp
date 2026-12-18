//! The signal bus: cross-pod transport for real-time signals.
//!
//! The bus moves signals BETWEEN router pods. Local fanout to a pod's own
//! subscribers continues to use the router's existing per-connection send path
//! (the bus does not own session mailboxes). A pod:
//!
//! - registers interest in the NATS subjects covering its local subscriptions
//!   ([`SignalBus::subscribe`] / [`SignalBus::unsubscribe`]),
//! - publishes locally-originated signals so other interested pods receive them
//!   ([`SignalBus::publish`]), and
//! - delivers inbound cross-pod signals ([`InboundSignal`]) through its existing
//!   local fanout.
//!
//! The default [`LocalSignalBus`] does nothing and reports [`SignalBus::is_local`]
//! as true, so a single process behaves exactly as a non-clustered router and
//! skips all bus interaction.

use async_trait::async_trait;
use bytes::Bytes;

/// A signal received from another pod, to be decoded and fanned out to local
/// subscribers via the router's normal path.
#[derive(Debug, Clone)]
pub struct InboundSignal {
    /// The bus subject the signal arrived on. This is load-bearing for
    /// dispatch: the router's inbound task hands it to delivery so a reserved
    /// subject (for example a per-pod mailbox) can be routed differently from
    /// an address-derived subject. For an address-derived subject the
    /// authoritative CLASP address is still the one inside `payload`.
    pub subject: String,
    /// The pod id of the publisher, as carried by the transport (for NATS, the
    /// `origin` given to `NatsSignalBus::connect`, which must equal the
    /// publishing router's pod id). It is never this pod's own id: a bus drops
    /// its own echoed signals before they become an `InboundSignal`. It gives
    /// the receiver a deterministic, cluster-wide tiebreak between pods.
    pub origin: String,
    /// The encoded CLASP message (a `Publish` or `Set`) to decode and deliver
    /// locally.
    pub payload: Vec<u8>,
}

/// Errors from a signal bus backend.
#[derive(Debug, thiserror::Error)]
pub enum BusError {
    /// Publishing a signal to the bus failed.
    #[error("signal bus publish failed: {0}")]
    Publish(String),
    /// Registering or dropping interest failed.
    #[error("signal bus subscribe failed: {0}")]
    Subscribe(String),
    /// Connecting to the bus backend failed.
    #[error("signal bus connection failed: {0}")]
    Connection(String),
}

/// Result alias for bus operations.
pub type BusResult<T> = Result<T, BusError>;

/// Cross-pod transport for real-time signals.
///
/// Implementations carry encoded CLASP signals between router pods keyed by
/// NATS-style subject. Local delivery is the router's responsibility; this
/// trait only crosses the pod boundary. The trait is intentionally a thin
/// transport: subject mapping lives in [`crate::subject`], and the receiving
/// pod re-runs its local subscription trie to deliver precisely.
#[async_trait]
pub trait SignalBus: Send + Sync {
    /// Publish an encoded signal to `subject` for other pods with interest.
    /// Takes `Bytes` so the already-encoded message is moved, not copied, on
    /// the cross-pod hot path.
    async fn publish(&self, subject: &str, payload: Bytes) -> BusResult<()>;

    /// Register interest in `subject` so inbound signals on it are received.
    /// Implementations are idempotent; the caller refcounts overlapping
    /// subscriptions across local subscribers.
    async fn subscribe(&self, subject: &str) -> BusResult<()>;

    /// Drop interest in `subject`.
    async fn unsubscribe(&self, subject: &str) -> BusResult<()>;

    /// Whether this bus performs no cross-pod work. When true, the router skips
    /// all bus interaction (the single-process default).
    fn is_local(&self) -> bool;

    /// How many times the bus has reconnected after losing its connection.
    /// Signals published while it was away were not delivered, so when this
    /// changes the router fetches the values of every subject it holds
    /// again. A bus that never reconnects returns 0.
    fn reconnects(&self) -> u64 {
        0
    }

    /// How the bus connection is doing, for metrics. The default reports a
    /// connected bus with [`reconnects`](Self::reconnects) and no losses.
    fn health(&self) -> BusHealth {
        BusHealth {
            connected: true,
            reconnects: self.reconnects(),
            ..BusHealth::default()
        }
    }
}

/// A snapshot of a bus connection's state, from [`SignalBus::health`]. The
/// counts run from when the bus connected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BusHealth {
    /// Whether the bus is connected now. Signals published while it is not
    /// may be lost.
    pub connected: bool,
    /// Times the bus reconnected after losing its connection.
    pub reconnects: u64,
    /// Times the server dropped signals for this pod because a subscription
    /// buffer was full (the pod was not keeping up).
    pub slow_consumer_events: u64,
    /// Signals this pod dropped instead of publishing, because too many were
    /// waiting for a slow or unreachable server.
    pub dropped_publishes: u64,
    /// Signals held while the server was away or slow and then dropped as
    /// stale: a SET replaced by a later one to the same address, stream and
    /// gesture samples, events past the max event age.
    pub stale_publishes: u64,
}

/// The default in-process bus: a no-op null object.
///
/// Signals never leave the process, so every method succeeds without doing
/// anything and [`SignalBus::is_local`] is true. A router with this bus behaves
/// exactly as a non-clustered router; it produces no [`InboundSignal`]s.
#[derive(Debug, Default, Clone)]
pub struct LocalSignalBus;

impl LocalSignalBus {
    /// Create the default in-process bus.
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl SignalBus for LocalSignalBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> BusResult<()> {
        Ok(())
    }

    async fn subscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }

    async fn unsubscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }

    fn is_local(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_bus_is_local_and_inert() {
        let bus = LocalSignalBus::new();
        assert!(bus.is_local());
        assert!(bus
            .publish("clasp.a.b", Bytes::from_static(b"payload"))
            .await
            .is_ok());
        assert!(bus.subscribe("clasp.a.>").await.is_ok());
        assert!(bus.unsubscribe("clasp.a.>").await.is_ok());
    }

    #[tokio::test]
    async fn usable_as_trait_object() {
        let bus: Box<dyn SignalBus> = Box::new(LocalSignalBus::new());
        assert!(bus.is_local());
        assert!(bus.publish("clasp.x", Bytes::new()).await.is_ok());
    }
}
