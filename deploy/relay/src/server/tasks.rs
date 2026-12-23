//! Tasks the relay runs beside the router: interval rules, the federation
//! leaf, and the slow-consumer report of the signal bus.

#[cfg(any(feature = "rules", feature = "nats"))]
use std::sync::Arc;
#[cfg(feature = "rules")]
use std::time::Duration;

#[cfg(any(feature = "rules", feature = "federation"))]
use clasp_router::Router;
#[cfg(feature = "rules")]
use clasp_router::RouterState;

#[cfg(feature = "federation")]
use crate::config::RelayConfig;

/// Run each interval rule on its period, on this pod only.
#[cfg(feature = "rules")]
pub(super) fn spawn_interval_rules(
    router: &Router,
    state: &Arc<RouterState>,
    interval_rules: super::app_rules::IntervalRules,
) {
    if interval_rules.is_empty() {
        return;
    }
    let Some(rules_engine) = router.rules_engine().cloned() else {
        return;
    };
    for (rule_id, seconds) in interval_rules {
        if seconds == 0 {
            // A zero period would panic the timer, as it did in 4.5.
            tracing::warn!(
                "Rule '{rule_id}' has on_interval seconds 0 and never runs: give at least 1"
            );
            continue;
        }
        let engine = Arc::clone(&rules_engine);
        let state = Arc::clone(state);
        let deliverer = router.deliverer();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(seconds));
            loop {
                interval.tick().await;
                let actions = engine
                    .lock()
                    .evaluate_interval(&rule_id, |addr| state.get(addr));
                if !actions.is_empty() {
                    deliverer.execute_rule_actions(actions);
                }
            }
        });
    }
}

/// Join the federation hub as a leaf, if `--federation-hub` is set.
#[cfg(feature = "federation")]
pub(super) fn spawn_federation_leaf(router: &Router, config: &RelayConfig) {
    let Some(ref hub_url) = config.federation_hub else {
        return;
    };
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
    let fed_deliverer = router.deliverer();
    tracing::info!(
        "Federation: leaf mode, hub={}, id={}, namespaces={:?}",
        hub_url,
        fed_config.router_id,
        fed_config.owned_namespaces
    );
    tokio::spawn(async move {
        crate::federation::run_federation_leaf(fed_config, fed_deliverer).await;
    });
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
