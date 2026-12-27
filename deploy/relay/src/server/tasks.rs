//! Tasks the relay runs beside the router: the federation leaf and the
//! slow-consumer report of the signal bus. Interval rules have their own
//! module.

#[cfg(feature = "nats")]
use std::sync::Arc;

#[cfg(feature = "federation")]
use clasp_router::Router;

#[cfg(feature = "federation")]
use crate::config::RelayConfig;

/// Join the federation hub as a leaf, if `--federation-hub` is set, and
/// return how the link is doing.
#[cfg(feature = "federation")]
pub(super) fn spawn_federation_leaf(
    router: &Router,
    config: &RelayConfig,
) -> Option<std::sync::Arc<crate::federation_status::LinkStatus>> {
    let hub_url = config.federation_hub.as_ref()?;
    let fed_config = clasp_federation::FederationConfig {
        mode: clasp_federation::FederationMode::Leaf {
            hub_endpoint: hub_url.clone(),
        },
        router_id: config.federation_id.clone().unwrap_or_else(|| {
            // Generate a unique ID from CPSK token generator
            let token = clasp_core::security::CpskValidator::generate_token();
            format!("relay-{}", &token[5..21])
        }),
        owned_namespaces: if config.federation_namespace.is_empty() {
            vec!["/**".to_string()]
        } else {
            config.federation_namespace.clone()
        },
        auth_token: config.federation_token.clone(),
        ..Default::default()
    };
    let status = crate::federation_status::LinkStatus::new(
        hub_url,
        &fed_config.router_id,
        &fed_config.owned_namespaces,
        fed_config.auth_token.is_some(),
    );
    let fed_deliverer = router.deliverer();
    tracing::info!(
        "Federation: leaf mode, hub={}, id={}, namespaces={:?}",
        hub_url,
        fed_config.router_id,
        fed_config.owned_namespaces
    );
    let link = std::sync::Arc::clone(&status);
    tokio::spawn(async move {
        crate::federation::run_federation_leaf(fed_config, fed_deliverer, link).await;
    });
    Some(status)
}

/// How often the slow-consumer counter of the signal bus is checked.
#[cfg(feature = "nats")]
const SLOW_CONSUMER_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Report cross-pod signals lost on this pod. A slow-consumer event means
/// the NATS client dropped a message because the router was not draining
/// the bus fast enough.
#[cfg(feature = "nats")]
pub(super) fn spawn_slow_consumer_log(nats_bus: &super::cluster::NatsBus) {
    let Some(bus) = nats_bus.clone() else {
        return;
    };
    let bus: Arc<clasp_bus::NatsSignalBus> = bus;
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(SLOW_CONSUMER_LOG_INTERVAL);
        interval.tick().await; // skip first immediate tick
        let mut reported = 0u64;
        loop {
            interval.tick().await;
            let total = bus.slow_consumer_events();
            if total > reported {
                tracing::warn!(
                    "Signal bus: {} new slow-consumer event(s) ({} total); cross-pod signals \
                     are being dropped on this pod",
                    total - reported,
                    total
                );
                reported = total;
            }
        }
    });
}
