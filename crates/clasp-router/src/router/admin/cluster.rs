//! The cluster this pod is on, as the router sees it: its connection to
//! the shared signal bus and the other pods it hears there, and the
//! federation peers connected to it.

use std::time::{Duration, Instant};

use super::RouterAdmin;
use crate::session::Peer;

/// This pod and the cluster it is on.
#[derive(Clone, Debug)]
pub struct ClusterView {
    pub pod_id: String,
    /// The shared signal bus, or `None` for a router on its own.
    pub bus: Option<BusView>,
}

/// This pod's connection to the shared signal bus.
#[derive(Clone, Debug)]
pub struct BusView {
    pub connected: bool,
    /// Times the bus reconnected after losing its connection.
    pub reconnects: u64,
    /// Times the server dropped signals for this pod because it was not
    /// keeping up.
    pub slow_consumer_events: u64,
    /// Signals this pod dropped instead of publishing to a slow or
    /// unreachable server.
    pub dropped_publishes: u64,
    /// Signals held while the server was away and then dropped as stale.
    pub stale_publishes: u64,
    /// Bus subjects this pod holds for its subscribers.
    pub subjects: usize,
    /// Whether a pod asks the others for current values when a client
    /// subscribes to something it does not hold.
    pub state_sync: bool,
    /// The other pods heard from, most recently heard first.
    pub pods: Vec<PodSeen>,
}

/// Another pod, by its beats on the bus.
#[derive(Clone, Debug)]
pub struct PodSeen {
    pub pod_id: String,
    pub heard_ago: Duration,
    /// Heard recently enough to be taken as alive.
    pub alive: bool,
}

/// A federation peer connected to this router (a leaf, when this router
/// is the hub).
#[derive(Clone, Debug)]
pub struct FederationPeer {
    pub session_id: String,
    /// The name the peer gave in its HELLO.
    pub name: String,
    /// The router id the peer announced, once it has.
    pub router_id: Option<String>,
    /// The namespace patterns it declared.
    pub namespaces: Vec<String>,
    pub peer: Option<Peer>,
    pub connected_for: Duration,
    pub frames_in: u64,
    pub frames_out: u64,
}

impl RouterAdmin {
    /// This pod and, on a cluster, its bus connection and the pods it hears.
    pub fn cluster(&self) -> ClusterView {
        let bus = self.bus.health().map(|(health, subjects)| BusView {
            connected: health.connected,
            reconnects: health.reconnects,
            slow_consumer_events: health.slow_consumer_events,
            dropped_publishes: health.dropped_publishes,
            stale_publishes: health.stale_publishes,
            subjects,
            state_sync: self.bus.state_sync_enabled(),
            pods: self
                .bus
                .liveness()
                .seen(Instant::now())
                .into_iter()
                .map(|(pod_id, heard_ago, alive)| PodSeen {
                    pod_id,
                    heard_ago,
                    alive,
                })
                .collect(),
        });
        ClusterView {
            pod_id: self.pod_id.clone(),
            bus,
        }
    }

    /// The federation peers connected now, longest connected first. Empty
    /// on a router built without the `federation` feature, which takes no
    /// peers.
    pub fn federation_peers(&self) -> Vec<FederationPeer> {
        #[cfg(feature = "federation")]
        {
            let mut peers: Vec<FederationPeer> = self
                .sessions
                .iter()
                .filter(|s| s.is_federation_peer())
                .map(|s| FederationPeer {
                    session_id: s.id.clone(),
                    name: s.name.clone(),
                    router_id: s.federation_router_id(),
                    namespaces: s.federation_namespaces(),
                    peer: s.peer(),
                    connected_for: s.created_at.elapsed(),
                    frames_in: s.outbox.frames().0,
                    frames_out: s.outbox.frames().1,
                })
                .collect();
            peers.sort_by_key(|p| std::cmp::Reverse(p.connected_for));
            peers
        }
        #[cfg(not(feature = "federation"))]
        {
            Vec::new()
        }
    }
}

#[cfg(test)]
#[path = "cluster_tests.rs"]
mod tests;
