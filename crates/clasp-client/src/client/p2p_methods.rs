//! The P2P side of the client (feature `p2p`): the signal and announce
//! subscriptions, and the calls that reach the P2P manager.

use super::*;

impl Clasp {
    /// Set up P2P subscriptions (internal, called after P2P manager is created)
    pub(super) async fn setup_p2p_subscriptions(&self, session_id: &str) -> Result<()> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            let signal_address = format!("{}{}", P2P_SIGNAL_PREFIX, session_id);
            let p2p_manager_signal = Arc::clone(p2p_manager);

            // Subscribe to P2P signals
            let _ = self
                .subscribe(&signal_address, move |value, address| {
                    // Relayed data is handled here, in the order it came; a
                    // task per signal could reorder it.
                    if p2p_manager_signal.deliver_relayed(address, &value) {
                        return;
                    }
                    let p2p = Arc::clone(&p2p_manager_signal);
                    let address = address.to_string(); // Clone the address string
                    tokio::spawn(async move {
                        if let Err(e) = p2p.handle_signal(&address, &value).await {
                            tracing::debug!("P2P signal handling error: {}", e);
                        }
                    });
                })
                .await?;

            // Subscribe to P2P announce
            let p2p_manager_announce = Arc::clone(p2p_manager);
            let _ = self
                .subscribe(clasp_core::P2P_ANNOUNCE, move |value, _| {
                    p2p_manager_announce.handle_announce(&value);
                })
                .await?;
        }
        Ok(())
    }

    /// Connect to a peer via P2P (requires p2p feature)
    pub async fn connect_to_peer(&self, peer_session_id: &str) -> Result<()> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.connect_to_peer(peer_session_id).await
        } else {
            Err(ClientError::Other(
                "P2P not configured. Use builder.p2p_config() to enable.".to_string(),
            ))
        }
    }

    /// Set P2P event callback (requires p2p feature)
    pub fn on_p2p_event<F>(&self, callback: F)
    where
        F: Fn(p2p::P2PEvent) + Send + Sync + 'static,
    {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.on_event(callback);
        }
    }

    /// Check if peer is connected via P2P (requires p2p feature)
    pub fn is_peer_connected(&self, peer_session_id: &str) -> bool {
        self.p2p_manager
            .as_ref()
            .map(|p2p| p2p.is_peer_connected(peer_session_id))
            .unwrap_or(false)
    }

    /// Send data to a peer via P2P (requires p2p feature)
    ///
    /// Returns `SendResult::P2P` if sent via direct P2P, `SendResult::Relay` if sent via server.
    /// Behavior depends on the current routing mode and connection state.
    pub async fn send_p2p(
        &self,
        peer_session_id: &str,
        data: bytes::Bytes,
        reliable: bool,
    ) -> Result<p2p::SendResult> {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager
                .send_to_peer(peer_session_id, data, reliable)
                .await
        } else {
            Err(ClientError::Other(
                "P2P not configured. Use builder.p2p_config() to enable.".to_string(),
            ))
        }
    }

    /// Set P2P routing mode (requires p2p feature)
    ///
    /// - `RoutingMode::PreferP2P` (default): Try P2P first, fall back to relay
    /// - `RoutingMode::P2POnly`: Only use P2P, fail if unavailable
    /// - `RoutingMode::ServerOnly`: Never use P2P, always relay
    pub fn set_p2p_routing_mode(&self, mode: clasp_core::p2p::RoutingMode) {
        if let Some(ref p2p_manager) = self.p2p_manager {
            p2p_manager.set_routing_mode(mode);
        }
    }

    /// Get current P2P routing mode (requires p2p feature)
    pub fn p2p_routing_mode(&self) -> clasp_core::p2p::RoutingMode {
        self.p2p_manager
            .as_ref()
            .map(|p2p| p2p.routing_mode())
            .unwrap_or_default()
    }
}
