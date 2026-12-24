//! What makes a relay one pod of a cluster: shared parameter state
//! (DefraDB or the NATS KV buckets), the NATS signal bus, a shared event
//! log and session presence.

#[cfg(any(feature = "nats", feature = "presence-redis"))]
use std::sync::Arc;
#[cfg(any(feature = "nats", feature = "presence-redis"))]
use std::time::Duration;

#[cfg(feature = "presence-redis")]
use crate::config::redact_url;
use anyhow::{Context, Result};
use clasp_router::Router;

use crate::config::RelayConfig;

/// The NATS bus this pod is on, if `--nats-url` is set.
#[cfg(feature = "nats")]
pub(super) type NatsBus = Option<Arc<clasp_bus::NatsSignalBus>>;
/// Without the `nats` feature there is never a bus.
#[cfg(not(feature = "nats"))]
pub(super) type NatsBus = ();

/// Attach the cluster backends `config` names to `router`, in the order
/// they depend on each other: the parameter store, the signal bus (and the
/// KV buckets on it), the event log (on JetStream when there is a bus) and
/// presence.
pub(super) async fn attach(
    mut router: Router,
    config: &RelayConfig,
    pod_id: &str,
) -> Result<(Router, NatsBus)> {
    router = attach_defra_state(router, config).await?;
    let (router, bus) = attach_bus(router, config, pod_id).await?;
    let router = attach_event_log(router, config, &bus).await?;
    let router = attach_presence(router, config).await?;
    Ok((router, bus))
}

/// Durable parameter state in DefraDB if selected. Every pod pointed at the
/// same DefraDB then shares one parameter store.
async fn attach_defra_state(router: Router, config: &RelayConfig) -> Result<Router> {
    if config.state_backend != "defra" {
        return Ok(router);
    }
    #[cfg(feature = "defra-state")]
    {
        let defra_url = config
            .defra_url
            .as_deref()
            .unwrap_or("http://localhost:9181");
        let router = router
            .with_defra_state(defra_url, clasp_router::DefraStateConfig::default())
            .await
            .with_context(|| format!("Failed to open DefraDB state at {}", defra_url))?;
        tracing::info!("State backend: DefraDB at {}", defra_url);
        Ok(router)
    }
    #[cfg(not(feature = "defra-state"))]
    {
        let _ = router;
        anyhow::bail!(
            "DefraDB state backend requires the 'defra-state' feature. Rebuild with --features defra-state"
        );
    }
}

/// Cross-pod signal bus if `--nats-url` is set. The bus origin is the
/// router's pod id: peers use it to drop their own echoes and to suppress
/// duplicates. With `--state-backend kv` the parameter buckets go on it too.
async fn attach_bus(
    #[cfg_attr(not(feature = "nats"), allow(unused_mut))] mut router: Router,
    config: &RelayConfig,
    #[cfg_attr(not(feature = "nats"), allow(unused_variables))] pod_id: &str,
) -> Result<(Router, NatsBus)> {
    #[cfg(feature = "nats")]
    let mut nats_bus: NatsBus = None;
    #[cfg(not(feature = "nats"))]
    let nats_bus: NatsBus = ();
    if let Some(ref nats_url) = config.nats_url {
        #[cfg(feature = "nats")]
        {
            let (bus, inbound) = crate::nats_connect::connect(
                config,
                nats_url,
                pod_id,
                crate::nats_connect::FIRST_CONNECT_WAIT,
            )
            .await?;
            if let Some(secs) = config.nats_max_event_age {
                bus.set_max_event_age(std::time::Duration::from_secs(secs));
            }
            let bus = Arc::new(bus);
            router = router.with_signal_bus(
                Arc::clone(&bus) as Arc<dyn clasp_router::SignalBus>,
                inbound,
            );
            if config.state_backend == "kv" {
                router = crate::param_kv::attach(router, &bus, &config.state_limits).await?;
            }
            nats_bus = Some(bus);
        }
        #[cfg(not(feature = "nats"))]
        {
            let _ = nats_url;
            anyhow::bail!(
                "The NATS signal bus requires the 'nats' feature. Rebuild with --features nats"
            );
        }
    }
    Ok((router, nats_bus))
}

/// Event log for resumable subscriptions if `--replay-pattern` is set: a
/// JetStream stream shared by the cluster with `--nats-url`, otherwise a
/// ring in this relay's memory.
async fn attach_event_log(
    router: Router,
    config: &RelayConfig,
    #[cfg_attr(not(feature = "nats"), allow(unused_variables))] nats_bus: &NatsBus,
) -> Result<Router> {
    if config.replay_patterns.is_empty() {
        return Ok(router);
    }
    #[cfg(feature = "nats")]
    let shared = match nats_bus {
        Some(bus) => {
            let mut log_config = clasp_bus::JetStreamLogConfig {
                max_age: Duration::from_secs(config.replay_max_age),
                max_bytes: i64::try_from(config.replay_max_bytes).unwrap_or(i64::MAX),
                ..Default::default()
            };
            if let Some(ref stream) = config.replay_stream {
                log_config.stream = stream.clone();
            }
            if let Some(replicas) = config.replay_replicas {
                log_config.replicas = replicas;
            }
            let stream = log_config.stream.clone();
            let log = clasp_bus::JetStreamLog::open(bus.client(), log_config)
                .await
                .with_context(|| {
                    format!("Failed to set up the JetStream event log stream {stream}")
                })?;
            let log = clasp_router::EventLog::shared(&config.replay_patterns, Arc::new(log))
                .context("Invalid --replay-pattern")?;
            tracing::info!(
                "Event log: JetStream stream {} for {}",
                stream,
                config.replay_patterns.join(", ")
            );
            Some(log)
        }
        None => None,
    };
    #[cfg(not(feature = "nats"))]
    let shared: Option<clasp_router::EventLog> = None;
    let log = match shared {
        Some(log) => log,
        None => {
            let log = clasp_router::EventLog::new(clasp_router::ReplayConfig {
                patterns: config.replay_patterns.clone(),
                max_bytes: usize::try_from(config.replay_max_bytes).unwrap_or(usize::MAX),
                max_age: std::time::Duration::from_secs(config.replay_max_age),
                ..Default::default()
            })
            .context("Invalid --replay-pattern")?;
            tracing::info!(
                "Event log: in memory (single relay) for {}",
                config.replay_patterns.join(", ")
            );
            log
        }
    };
    Ok(router.with_event_log(std::sync::Arc::new(log)))
}

/// Session presence if `--redis-url` is set. The router registers each
/// session under its pod id, heartbeats them, and routes a direct message
/// for a session on another pod to that pod's mailbox on the signal bus.
/// `validate_cluster` already rejected `--redis-url` without `--nats-url`.
async fn attach_presence(router: Router, config: &RelayConfig) -> Result<Router> {
    let Some(ref redis_url) = config.redis_url else {
        return Ok(router);
    };
    #[cfg(feature = "presence-redis")]
    {
        let ttl = Duration::from_secs(config.presence_ttl);
        let store = clasp_presence::RedisPresence::connect(redis_url, ttl)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e))
            .with_context(|| {
                format!(
                    "Failed to connect to Redis presence at {}",
                    redact_url(redis_url)
                )
            })?;
        Ok(router
            .with_presence(Arc::new(store))
            .with_presence_heartbeat(Duration::from_secs(config.presence_heartbeat)))
    }
    #[cfg(not(feature = "presence-redis"))]
    {
        let _ = (router, redis_url);
        anyhow::bail!(
            "Redis presence requires the 'presence-redis' feature. Rebuild with --features presence-redis"
        );
    }
}

/// Name of the NATS auth method in use, for the startup banner.
pub(super) fn nats_auth_label(config: &RelayConfig) -> &'static str {
    let url_auth = config
        .nats_url
        .as_deref()
        .and_then(crate::config::nats_url_credentials)
        .map(|(_, password)| password.is_some());
    let auth = if let Some(with_password) = url_auth {
        if with_password {
            "user/password"
        } else {
            "token"
        }
    } else if config.nats_user.is_some() {
        "user/password"
    } else if config.nats_token.is_some() {
        "token"
    } else if config.nats_creds.is_some() {
        "credentials file"
    } else {
        "none"
    };
    match (auth, config.nats_require_tls) {
        ("user/password", true) => "user/password, TLS required",
        ("token", true) => "token, TLS required",
        ("credentials file", true) => "credentials file, TLS required",
        (_, true) => "none, TLS required",
        (auth, false) => auth,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nats_auth_label_names_the_method() {
        let none = RelayConfig::default();
        assert_eq!(nats_auth_label(&none), "none");
        let token = RelayConfig {
            nats_token: Some("t".into()),
            nats_require_tls: true,
            ..Default::default()
        };
        assert_eq!(nats_auth_label(&token), "token, TLS required");
    }
}
