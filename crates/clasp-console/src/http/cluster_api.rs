//! Cluster and Federation: this pod, the bus it shares with other pods
//! and the pods it hears; the federation link to a hub and the leaves
//! connected here. All of it is read only, so everyone signed in sees it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use super::guard::Caller;
use super::{ApiResult, Shared};
use crate::federation_host::LeafLink;

#[derive(Serialize)]
pub(crate) struct PodBody {
    pod_id: String,
    heard_ms_ago: u64,
    alive: bool,
}

#[derive(Serialize)]
pub(crate) struct BusBody {
    connected: bool,
    reconnects: u64,
    slow_consumer_events: u64,
    dropped_publishes: u64,
    stale_publishes: u64,
    subjects: usize,
    state_sync: bool,
    pods: Vec<PodBody>,
}

#[derive(Serialize)]
pub(crate) struct ClusterBody {
    pod_id: String,
    bus: Option<BusBody>,
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

pub(crate) async fn cluster(State(state): State<Shared>, _: Caller) -> ApiResult<ClusterBody> {
    let view = state.router.cluster();
    Ok(Json(ClusterBody {
        pod_id: view.pod_id,
        bus: view.bus.map(|b| BusBody {
            connected: b.connected,
            reconnects: b.reconnects,
            slow_consumer_events: b.slow_consumer_events,
            dropped_publishes: b.dropped_publishes,
            stale_publishes: b.stale_publishes,
            subjects: b.subjects,
            state_sync: b.state_sync,
            pods: b
                .pods
                .into_iter()
                .map(|p| PodBody {
                    pod_id: p.pod_id,
                    heard_ms_ago: ms(p.heard_ago),
                    alive: p.alive,
                })
                .collect(),
        }),
    }))
}

#[derive(Serialize)]
pub(crate) struct PeerBody {
    session_id: String,
    name: String,
    router_id: Option<String>,
    namespaces: Vec<String>,
    /// Such as `websocket 10.0.0.7:51234`.
    remote: Option<String>,
    /// When it connected, in milliseconds since the epoch.
    connected_at: u64,
    frames_in: u64,
    frames_out: u64,
}

#[derive(Serialize)]
pub(crate) struct FederationBody {
    /// This router's link to its hub, when it is a leaf.
    leaf: Option<LeafLink>,
    /// Leaves connected to this router.
    peers: Vec<PeerBody>,
}

pub(crate) async fn federation(
    State(state): State<Shared>,
    _: Caller,
) -> ApiResult<FederationBody> {
    let now = SystemTime::now();
    let leaf = state.federation.read().unwrap().as_ref().map(|h| h.leaf());
    let peers = state
        .router
        .federation_peers()
        .into_iter()
        .map(|p| PeerBody {
            session_id: p.session_id,
            name: p.name,
            router_id: p.router_id,
            namespaces: p.namespaces,
            remote: p.peer.map(|peer| match peer.addr {
                Some(addr) => format!("{} {addr}", peer.transport),
                None => peer.transport.to_string(),
            }),
            connected_at: now
                .checked_sub(p.connected_for)
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(ms)
                .unwrap_or(0),
            frames_in: p.frames_in,
            frames_out: p.frames_out,
        })
        .collect();
    Ok(Json(FederationBody { leaf, peers }))
}
