//! The router the relay serves, built from its configuration.

use std::time::Duration;

use clasp_core::SecurityMode;
use clasp_router::{Router, RouterConfig, RouterStateConfig};

use crate::config::RelayConfig;

/// A router for `config`, with this process's `pod_id`. The cluster, the
/// journal, the rules and the auth validators are attached later.
pub(super) fn new_router(config: &RelayConfig, pod_id: &str) -> Router {
    let router_config = RouterConfig {
        name: config.name.clone(),
        security_mode: security_mode(config),
        max_sessions: config.max_sessions,
        session_timeout: config.session_timeout,
        features: ["param", "event", "stream", "timeline", "gesture"]
            .into_iter()
            .chain(cfg!(feature = "federation").then_some("federation"))
            .map(str::to_string)
            .collect(),
        max_subscriptions_per_session: config.max_subscriptions,
        gesture_coalescing: true,
        gesture_coalesce_interval_ms: 16,
        max_messages_per_second: config.rate.per_second,
        rate_limit_burst: config.rate.burst,
        rate_limiting_enabled: config.rate.per_second > 0,
        state_config: state_config(config),
    };

    Router::new(router_config)
        .with_pod_id(pod_id)
        .with_token_recheck(Duration::from_secs(config.token_recheck))
        .with_bus_subject_limit(config.max_bus_subjects)
        // Late-joiner values from other pods. With DefraDB or the KV
        // buckets every pod reads the same store, so there is no one to ask.
        .with_bus_state_sync(!config.no_bus_state_sync && config.state_backend == "memory")
        .with_welcome_snapshot(
            config
                .state_limits
                .welcome_snapshot(config.nats_url.is_some()),
        )
}

/// Authenticated when the auth endpoints are on, open otherwise.
pub(super) fn security_mode(config: &RelayConfig) -> SecurityMode {
    if config.auth_port.is_some() {
        SecurityMode::Authenticated
    } else {
        SecurityMode::Open
    }
}

/// The state store's TTLs and limits.
fn state_config(config: &RelayConfig) -> RouterStateConfig {
    let mut state_config = if config.no_ttl {
        tracing::info!("TTL disabled: parameters and signals persist indefinitely");
        RouterStateConfig::unlimited()
    } else {
        let param_ttl = (config.param_ttl > 0).then(|| Duration::from_secs(config.param_ttl));
        let signal_ttl = (config.signal_ttl > 0).then(|| Duration::from_secs(config.signal_ttl));
        tracing::info!(
            "TTL enabled: param_ttl={:?}, signal_ttl={:?}",
            param_ttl,
            signal_ttl
        );
        RouterStateConfig {
            param_config: clasp_core::state::StateStoreConfig {
                max_params: Some(100_000),
                max_bytes: None,
                param_ttl,
                eviction: clasp_core::state::EvictionStrategy::Lru,
            },
            signal_ttl,
            max_signals: Some(100_000),
        }
    };
    config.state_limits.apply(&mut state_config.param_config);
    state_config
}
