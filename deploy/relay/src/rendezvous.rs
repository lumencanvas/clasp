//! The rendezvous server for WAN discovery: off unless `--rendezvous-port`
//! is set. With authentication on, registering and discovering need a
//! token the relay accepts.

use crate::config::{RendezvousConfig, RendezvousServer};
use clasp_core::security::TokenValidator;
use std::net::SocketAddr;
use std::sync::Arc;

/// Serve rendezvous on `host:port` (nothing when `port` is 0).
pub async fn start(
    host: &str,
    port: u16,
    ttl: u64,
    validator: Option<Arc<dyn TokenValidator>>,
) -> anyhow::Result<()> {
    if port == 0 {
        return Ok(());
    }
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    tracing::info!("Rendezvous TTL: {}s", ttl);
    let mut server = RendezvousServer::new(RendezvousConfig {
        ttl,
        ..Default::default()
    });
    match validator {
        Some(validator) => server = server.with_validator(validator),
        None => tracing::warn!(
            "Rendezvous is open: anyone who reaches port {port} can register and discover"
        ),
    }
    crate::http_serve::serve(
        "Rendezvous",
        addr,
        server.router(),
        crate::http_serve::Timeouts::default(),
    )
    .await?;
    Ok(())
}
