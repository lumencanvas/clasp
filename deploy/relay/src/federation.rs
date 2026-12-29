//! Federation leaf mode for CLASP relay.
//!
//! Connects to a hub router via WebSocket and bridges state between local
//! and remote routers using namespace-scoped forwarding.

use clasp_core::Message;
use clasp_federation::{FederationConfig, FederationLink, FederationManager, LinkEvent};
use clasp_router::Deliverer;
use clasp_transport::{Transport, WebSocketTransport};
use std::sync::Arc;

use crate::federation_status::LinkStatus;

/// Run the federation leaf, connecting to a hub and bridging state.
///
/// This function connects to the hub, runs the federation protocol, and
/// processes events in a loop. On disconnect, it reconnects if configured.
pub async fn run_federation_leaf(
    config: FederationConfig,
    deliverer: Deliverer,
    status: Arc<LinkStatus>,
) {
    let mut manager = FederationManager::new(config.clone());
    let event_tx = manager.event_sender();
    let mut event_rx = manager
        .take_event_receiver()
        .expect("event receiver already taken");

    let hub_endpoint = match &config.mode {
        clasp_federation::FederationMode::Leaf { hub_endpoint } => hub_endpoint.clone(),
        _ => {
            tracing::error!("Federation: expected Leaf mode");
            return;
        }
    };

    // Spawn connection task
    let conn_config = config.clone();
    let conn_tx = event_tx.clone();
    let conn_status = Arc::clone(&status);
    tokio::spawn(async move {
        let mut attempt = 0u32;
        loop {
            tracing::info!("Federation: connecting to hub {}", hub_endpoint);
            conn_status.connecting();
            match WebSocketTransport::connect(&hub_endpoint).await {
                Ok((sender, receiver)) => {
                    attempt = 0;
                    let link = FederationLink::new(
                        conn_config.clone(),
                        Arc::new(sender),
                        conn_tx.clone(),
                    );
                    match link.run(Box::new(receiver)).await {
                        Ok(()) => conn_status.ended("the hub closed the link".into()),
                        Err(e) => {
                            tracing::warn!("Federation link ended: {}", e);
                            conn_status.ended(format!("the link ended: {e}"));
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("Federation: connection failed: {}", e);
                    conn_status.ended(format!("could not connect: {e}"));
                }
            }

            if !conn_config.auto_reconnect {
                tracing::info!("Federation: auto_reconnect disabled, stopping");
                conn_status.stopped("reconnecting is off".into());
                break;
            }

            attempt += 1;
            if conn_config.max_reconnect_attempts > 0
                && attempt >= conn_config.max_reconnect_attempts
            {
                tracing::error!(
                    "Federation: max reconnect attempts ({}) reached",
                    conn_config.max_reconnect_attempts
                );
                conn_status.stopped(format!(
                    "gave up after {} attempts",
                    conn_config.max_reconnect_attempts
                ));
                break;
            }

            tracing::info!(
                "Federation: reconnecting in {:?} (attempt {})",
                conn_config.reconnect_delay,
                attempt
            );
            conn_status.waiting(conn_config.reconnect_delay);
            tokio::time::sleep(conn_config.reconnect_delay).await;
        }
    });

    // Process events from the federation link
    while let Some(event) = event_rx.recv().await {
        manager.process_event(&event).await;

        match event {
            LinkEvent::RemoteSet {
                address,
                value,
                revision: _,
                origin,
            } => {
                // Applied and delivered in order with every other write to
                // the address. Each local subscriber gets what its scopes and
                // the relay's visibility policy let it see. The revision is
                // the hub's, not this relay's, so it is no expected revision:
                // the hub's writes apply in the order they arrive.
                status.received();
                match deliverer.write(&address, value, &origin, None) {
                    Ok(rev) => {
                        tracing::debug!(
                            "Federation: applied remote SET {} rev={}",
                            address,
                            rev
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Federation: failed to apply remote SET {}: {:?}",
                            address,
                            e
                        );
                    }
                }
            }
            LinkEvent::RemotePublish { message, origin } => {
                // Extract address from the publish message for subscriber lookup
                if let Message::Publish(ref pub_msg) = message {
                    status.received();
                    deliverer.deliver(&message);
                    tracing::debug!(
                        "Federation: forwarded remote PUBLISH on {} from {}",
                        pub_msg.address,
                        origin
                    );
                } else {
                    tracing::debug!("Federation: received non-publish remote message from {}", origin);
                }
            }
            LinkEvent::Connected { router_id } => {
                tracing::info!("Federation: connected to hub {}", router_id);
                status.connected(router_id);
            }
            LinkEvent::Disconnected { router_id, reason } => {
                tracing::info!(
                    "Federation: disconnected from {} ({:?})",
                    router_id,
                    reason
                );
            }
            LinkEvent::PeerNamespaces {
                router_id,
                patterns,
            } => {
                tracing::info!(
                    "Federation: hub {} declared namespaces: {:?}",
                    router_id,
                    patterns
                );
                status.hub_namespaces(patterns);
            }
            LinkEvent::SyncComplete {
                router_id,
                pattern,
                revision,
            } => {
                tracing::info!(
                    "Federation: sync complete with {} for {} at rev {}",
                    router_id,
                    pattern,
                    revision
                );
                status.synced(pattern);
            }
        }
    }
}
