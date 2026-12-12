//! Serving the relay's HTTP apps (auth, admin).

use std::net::SocketAddr;

use anyhow::Context;
use axum::Router;

/// Bind `addr` and serve `app` in the background. Binding happens before
/// this returns, so a port in use fails startup.
pub async fn spawn(name: &'static str, addr: SocketAddr, app: Router) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("{name}: cannot listen on {addr}"))?;
    tracing::info!("{}: http://{}", name, addr);
    tokio::spawn(async move {
        let service = app.into_make_service_with_connect_info::<SocketAddr>();
        if let Err(e) = axum::serve(listener, service).await {
            tracing::error!("{} server error: {}", name, e);
        }
    });
    Ok(())
}
