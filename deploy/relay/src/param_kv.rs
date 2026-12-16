//! `--state-backend kv`: the cluster's params in NATS JetStream key-value
//! buckets (see [`clasp_router::Router::with_param_kv`]).

use std::sync::Arc;

use anyhow::Context;
use clasp_bus::{NatsSignalBus, ParamKv, ParamKvConfig};
use clasp_router::Router;

/// Open the buckets on `bus`'s connection and hand them to `router`, with
/// the replicas, the cache keep time and the strict params `limits` set.
pub async fn attach(
    router: Router,
    bus: &NatsSignalBus,
    limits: &crate::config::StateLimitArgs,
) -> anyhow::Result<Router> {
    let replicas = limits.kv_replicas;
    let config = ParamKvConfig {
        replicas,
        ..Default::default()
    };
    let prefix = config.prefix.clone();
    let kv = ParamKv::open(bus.client(), config).await.with_context(|| {
        format!("Failed to set up the param buckets {prefix}-00 to -15 (NATS 2.11+ with JetStream)")
    })?;
    tracing::info!(
        "State backend: NATS key-value buckets {prefix}-00 to -15, {replicas} replica(s)"
    );
    let strict = limits.strict_params().map_err(anyhow::Error::msg)?;
    if !strict.is_empty() {
        tracing::info!(
            "Strict params: {} (lock lease {} s)",
            limits.strict_params.join(", "),
            limits.strict_lock_lease
        );
    }
    Ok(router
        .with_param_kv(Arc::new(kv))
        .with_param_cache_keep(limits.param_cache_keep())
        .with_strict_params(strict)
        .with_strict_lock_lease(std::time::Duration::from_secs(limits.strict_lock_lease)))
}
