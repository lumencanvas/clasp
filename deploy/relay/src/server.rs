//! Server orchestration: builds the router from a [`RelayConfig`], attaches
//! what the configuration names, starts the side servers and serves until
//! shutdown. Each step lives in a module of its own; `run` keeps their
//! order.

mod app_rules;
mod auth_servers;
mod cluster;
#[cfg(feature = "rules")]
mod interval_rules;
#[cfg(feature = "journal")]
mod journal;
mod persist;
mod protocols;
mod router_setup;
mod shutdown;
mod tasks;
#[cfg(feature = "websocket")]
mod ws_tls;

use crate::config::{boot_pod_id, RelayConfig};

#[cfg(feature = "metrics")]
use anyhow::Context;
use anyhow::Result;
use std::net::SocketAddr;
use std::sync::Arc;

/// Main server entry point.
///
/// Accepts a [`RelayConfig`] built either from CLI args or programmatically.
/// The binary entrypoint does `Cli::parse()` -> `RelayConfig::try_from(cli)` -> `run(config)`.
pub async fn run(mut config: RelayConfig) -> Result<()> {
    // The same rustls provider the binary installs, so an embedder's NATS
    // over TLS does not panic. A provider installed before is kept.
    crate::crypto::install_crypto_provider();

    tracing::info!("╔══════════════════════════════════════════════════════════════╗");
    tracing::info!("║           CLASP Multi-Protocol Relay Server                  ║");
    tracing::info!("╚══════════════════════════════════════════════════════════════╝");

    for warning in config.read_as_4x().map_err(anyhow::Error::msg)? {
        tracing::warn!("{}", warning);
    }
    config.validate_startup().map_err(anyhow::Error::msg)?;

    // Start Prometheus metrics exporter if configured
    #[cfg(feature = "metrics")]
    if let Some(metrics_port) = config.metrics_port {
        let metrics_addr = SocketAddr::new(config.listen.metrics_host, metrics_port);
        let handle = crate::metrics_export::install()
            .context("Failed to install Prometheus metrics recorder")?;
        let app = axum::Router::new().route(
            "/metrics",
            axum::routing::get(move || std::future::ready(handle.render())),
        );
        crate::http_serve::spawn("Metrics", metrics_addr, app).await?;
    }

    check(&config)?;

    // The pod id identifies this process start in a cluster. It is built once
    // here and given to the router, the signal bus (as its origin) and, later,
    // the presence store. All three must hold the same string.
    let pod_id = boot_pod_id(config.pod_id.as_deref());

    let router = router_setup::new_router(&config, &pod_id);
    #[cfg_attr(not(feature = "nats"), allow(unused_variables))]
    let (router, nats_bus) = cluster::attach(router, &config, &pod_id).await?;
    #[cfg(feature = "journal")]
    let (router, journal) = journal::attach(router, &config).await?;
    #[cfg(feature = "rules")]
    let router = app_rules::attach_rules(router, &config)?;
    #[cfg(feature = "lens")]
    let router = app_rules::attach_lenses(router, &config)?;
    let mut router = router;
    let write_validator = config.write_validator.take();
    let snapshot_filter = config.snapshot_filter.take();
    app_rules::attach_validators(&mut router, &config, write_validator, snapshot_filter);
    persist::restore(&router, &config)?;

    // Keys made in the console, checked beside the other tokens.
    #[cfg(feature = "console")]
    let console_keys = crate::console::keys(&config)?;
    crate::bridges::refuse_without_feature(&config)?;
    #[cfg(feature = "bridges")]
    let bridge_tokens = crate::bridges::tokens(&config);
    // The relay's token validator once auth is on, for other servers that
    // check tokens (rendezvous).
    #[cfg_attr(not(feature = "rendezvous"), allow(unused_variables))]
    let auth_validator = auth_servers::start(
        &mut router,
        &config,
        #[cfg(feature = "journal")]
        &journal,
        #[cfg(feature = "console")]
        console_keys.as_ref(),
        #[cfg(feature = "bridges")]
        bridge_tokens.as_ref(),
    )
    .await?;
    let router = Arc::new(router);
    #[cfg(feature = "bridges")]
    let bridges = crate::bridges::Hosting::start(&config, &router, bridge_tokens)?;

    let (multi_config, protocols) = protocols::multi_protocol_config(&config)?;
    protocols::log_banner(&config, &router, &protocols);
    persist::log_config(&config);
    // The leaf link starts before the console, which shows how it is doing.
    #[cfg(feature = "federation")]
    #[cfg_attr(not(feature = "console"), allow(unused_variables))]
    let federation_link = tasks::spawn_federation_leaf(&router, &config);
    #[cfg(feature = "console")]
    crate::console::start(
        &config,
        &router,
        &protocols,
        console_keys,
        #[cfg(feature = "bridges")]
        bridges.clone(),
        #[cfg(feature = "journal")]
        journal.clone(),
        #[cfg(feature = "federation")]
        federation_link,
    )?;
    #[cfg(not(feature = "console"))]
    if config.console.console {
        anyhow::bail!("this relay was built without the console; rebuild with the `console` feature");
    }
    tracing::info!("Router initialized, accepting connections...");
    #[cfg(feature = "announce")]
    let _announcer = match config.listen.announce {
        true => Some(crate::announce::start(&config.name, config.ws_port)?),
        false => None,
    };
    #[cfg(not(feature = "announce"))]
    if config.listen.announce {
        anyhow::bail!("this relay was built without mDNS announcement; rebuild with the `announce` feature");
    }

    #[cfg(feature = "rendezvous")]
    crate::rendezvous::start(
        &config.host,
        config.rendezvous_port,
        config.rendezvous_ttl,
        auth_validator.clone(),
    )
    .await?;

    let state = router.shared_state();
    #[cfg(feature = "rules")]
    interval_rules::spawn(&router, &state);
    persist::spawn_interval_writes(&state, &config);
    #[cfg(feature = "nats")]
    tasks::spawn_slow_consumer_log(&nats_bus);

    // Start health check server if configured
    let health = Arc::new(crate::health::HealthState::new());
    if let Some(health_port) = config.health_port {
        let health_addr = SocketAddr::new(config.listen.health_host, health_port);
        let app = crate::health::health_router(Arc::clone(&health));
        crate::http_serve::spawn("Health", health_addr, app).await?;
    }
    health.ready.store(true, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "console")]
    crate::managed::restart::serving();

    let drain = shutdown::Drain {
        health,
        drain_timeout: config.drain_timeout,
        persist: config.persist.clone(),
        #[cfg(feature = "nats")]
        nats_bus,
        #[cfg(feature = "bridges")]
        bridges,
    };
    shutdown::serve_until_shutdown(&router, multi_config, drain).await
}

/// Reject flag combinations that cannot work, before anything connects.
fn check(config: &RelayConfig) -> Result<()> {
    for warning in config.preflight().map_err(anyhow::Error::msg)? {
        tracing::warn!("{}", warning);
    }
    Ok(())
}
