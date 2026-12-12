//! Server orchestration: router setup, transport configuration, and main run loop.

use crate::config::{boot_pod_id, RelayConfig};
use crate::cpsk::{write_secret_file, SharedValidator};

use anyhow::{Context, Result};
use clasp_core::security::{CpskValidator, ValidatorChain};
use clasp_core::types::SnapshotMessage;
use clasp_core::SecurityMode;
use clasp_router::{MultiProtocolConfig, Router, RouterConfig, RouterState, RouterStateConfig};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::signal;

/// Main server entry point.
///
/// Accepts a [`RelayConfig`] built either from CLI args or programmatically.
/// The binary entrypoint does `Cli::parse()` -> `RelayConfig::from(cli)` -> `run(config)`.
pub async fn run(config: RelayConfig) -> Result<()> {
    tracing::info!("╔══════════════════════════════════════════════════════════════╗");
    tracing::info!("║           CLASP Multi-Protocol Relay Server                  ║");
    tracing::info!("╚══════════════════════════════════════════════════════════════╝");

    // Start Prometheus metrics exporter if configured
    #[cfg(feature = "metrics")]
    if let Some(metrics_port) = config.metrics_port {
        let metrics_addr = SocketAddr::new(config.listen.metrics_host, metrics_port);
        let handle = metrics_exporter_prometheus::PrometheusBuilder::new()
            .install_recorder()
            .context("Failed to install Prometheus metrics recorder")?;
        let app = axum::Router::new().route(
            "/metrics",
            axum::routing::get(move || std::future::ready(handle.render())),
        );
        crate::http_serve::spawn("Metrics", metrics_addr, app).await?;
    }

    // Reject cluster flag combinations that cannot work before anything connects.
    config.validate_cluster().map_err(anyhow::Error::msg)?;
    config
        .auth
        .check(config.auth_port, config.app_config.is_some(), config.token_ttl)
        .map_err(anyhow::Error::msg)?;
    config
        .listen
        .check(
            config.auth_port.is_some(),
            config.mqtt_port,
            config.cert.is_some() && config.key.is_some(),
            config.osc_port,
        )
        .map_err(anyhow::Error::msg)?;
    if let Some(app_config) = &config.app_config {
        app_config.validate().map_err(anyhow::Error::msg)?;
    }

    // The pod id identifies this process start in a cluster. It is built once
    // here and given to the router, the signal bus (as its origin) and, later,
    // the presence store. All three must hold the same string.
    let pod_id = boot_pod_id(config.pod_id.as_deref());
    let nats_auth = nats_auth_label(&config);

    // Create state store configuration based on config flags
    let mut state_config = if config.no_ttl {
        tracing::info!("TTL disabled: parameters and signals persist indefinitely");
        RouterStateConfig::unlimited()
    } else {
        let param_ttl = if config.param_ttl > 0 {
            Some(Duration::from_secs(config.param_ttl))
        } else {
            None
        };
        let signal_ttl = if config.signal_ttl > 0 {
            Some(Duration::from_secs(config.signal_ttl))
        } else {
            None
        };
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

    // Determine security mode based on auth
    let auth_enabled = config.auth_port.is_some();
    let security_mode = if auth_enabled {
        SecurityMode::Authenticated
    } else {
        SecurityMode::Open
    };

    // Create router configuration
    let router_config = RouterConfig {
        name: config.name.clone(),
        security_mode,
        max_sessions: config.max_sessions,
        session_timeout: config.session_timeout,
        features: {
            let mut f = vec![
                "param".to_string(),
                "event".to_string(),
                "stream".to_string(),
                "timeline".to_string(),
                "gesture".to_string(),
            ];
            #[cfg(feature = "federation")]
            f.push("federation".to_string());
            f
        },
        max_subscriptions_per_session: config.max_subscriptions,
        gesture_coalescing: true,
        gesture_coalesce_interval_ms: 16,
        max_messages_per_second: config.rate.per_second,
        rate_limit_burst: config.rate.burst,
        rate_limiting_enabled: config.rate.per_second > 0,
        state_config,
    };

    let mut router = Router::new(router_config)
        .with_pod_id(pod_id.clone())
        .with_token_recheck(Duration::from_secs(config.token_recheck))
        .with_bus_subject_limit(config.max_bus_subjects)
        // Late-joiner values from other pods. With DefraDB every pod reads
        // the same store, so there is nothing to fetch.
        .with_bus_state_sync(!config.no_bus_state_sync && config.state_backend != "defra");

    // Durable parameter state in DefraDB if selected. Every pod pointed at the
    // same DefraDB then shares one parameter store.
    if config.state_backend == "defra" {
        #[cfg(feature = "defra-state")]
        {
            let defra_url = config
                .defra_url
                .as_deref()
                .unwrap_or("http://localhost:9181");
            router = router
                .with_defra_state(defra_url, clasp_router::DefraStateConfig::default())
                .await
                .with_context(|| format!("Failed to open DefraDB state at {}", defra_url))?;
            tracing::info!("State backend: DefraDB at {}", defra_url);
        }
        #[cfg(not(feature = "defra-state"))]
        {
            anyhow::bail!("DefraDB state backend requires the 'defra-state' feature. Rebuild with --features defra-state");
        }
    }

    // Cross-pod signal bus if --nats-url is set. The bus origin is the router's
    // pod id: peers use it to drop their own echoes and to suppress duplicates.
    #[cfg(feature = "nats")]
    let mut nats_bus: Option<Arc<clasp_bus::NatsSignalBus>> = None;
    if let Some(ref nats_url) = config.nats_url {
        #[cfg(feature = "nats")]
        {
            let options = nats_connect_options(&config, &pod_id).await?;
            let (bus, inbound) = clasp_bus::NatsSignalBus::connect_with_options(
                nats_url,
                pod_id.clone(),
                options,
                clasp_bus::NatsSignalBus::DEFAULT_INBOUND_CAPACITY,
            )
            .await
            .with_context(|| format!("Failed to connect to NATS at {}", redact_url(nats_url)))?;
            let bus = Arc::new(bus);
            router = router.with_signal_bus(Arc::clone(&bus) as Arc<dyn clasp_router::SignalBus>, inbound);
            nats_bus = Some(bus);
        }
        #[cfg(not(feature = "nats"))]
        {
            let _ = nats_url;
            anyhow::bail!("The NATS signal bus requires the 'nats' feature. Rebuild with --features nats");
        }
    }

    // Event log for resumable subscriptions if --replay-pattern is set: a
    // JetStream stream shared by the cluster with --nats-url, otherwise a ring
    // in this relay's memory.
    if !config.replay_patterns.is_empty() {
        #[cfg(feature = "nats")]
        let shared = match nats_bus {
            Some(ref bus) => {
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
                    .with_context(|| format!("Failed to set up the JetStream event log stream {stream}"))?;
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
                    max_age: Duration::from_secs(config.replay_max_age),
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
        router = router.with_event_log(Arc::new(log));
    }

    // Session presence if --redis-url is set. The router registers each
    // session under its pod id, heartbeats them, and routes a direct message
    // for a session on another pod to that pod's mailbox on the signal bus.
    // validate_cluster already rejected --redis-url without --nats-url.
    if let Some(ref redis_url) = config.redis_url {
        #[cfg(feature = "presence-redis")]
        {
            let ttl = Duration::from_secs(config.presence_ttl);
            let store = clasp_presence::RedisPresence::connect(redis_url, ttl)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e))
                .with_context(|| {
                    format!("Failed to connect to Redis presence at {}", redact_url(redis_url))
                })?;
            router = router
                .with_presence(Arc::new(store))
                .with_presence_heartbeat(Duration::from_secs(config.presence_heartbeat));
        }
        #[cfg(not(feature = "presence-redis"))]
        {
            let _ = redis_url;
            anyhow::bail!("Redis presence requires the 'presence-redis' feature. Rebuild with --features presence-redis");
        }
    }

    // Wire journal if configured
    #[cfg(feature = "journal")]
    let journal_for_api: Option<Arc<dyn clasp_journal::Journal>>;
    #[cfg(feature = "journal")]
    {
        let journal_arc: Option<Arc<dyn clasp_journal::Journal>> = if let Some(ref path) = config.journal {
            if config.journal_backend == "defra" {
                #[cfg(feature = "defra")]
                {
                    let defra_url = config.defra_url.as_deref()
                        .unwrap_or("http://localhost:9181");
                    let journal = Arc::new(
                        clasp_journal_defra::DefraJournal::new(defra_url)
                            .await
                            .expect("Failed to connect to DefraDB")
                    );
                    tracing::info!("Journal: DefraDB at {}", defra_url);
                    Some(journal)
                }
                #[cfg(not(feature = "defra"))]
                {
                    anyhow::bail!("DefraDB journal backend requires the 'defra' feature. Rebuild with --features defra");
                }
            } else {
                let journal = Arc::new(
                    clasp_journal::SqliteJournal::new(
                        path.to_str().expect("journal path must be valid UTF-8"),
                    )
                    .expect("Failed to open journal database"),
                );
                tracing::info!("Journal: SQLite at {}", path.display());
                Some(journal)
            }
        } else if config.journal_memory {
            let journal = Arc::new(
                clasp_journal::SqliteJournal::in_memory()
                    .expect("Failed to create in-memory journal"),
            );
            tracing::info!("Journal: in-memory");
            Some(journal)
        } else {
            None
        };

        journal_for_api = journal_arc.as_ref().map(Arc::clone);

        if let Some(journal) = journal_arc {
            router = router.with_journal(journal);
        }
    }

    // Recover state from journal if available (after journal is wired, before serving)
    #[cfg(feature = "journal")]
    if config.journal.is_some() || config.journal_memory {
        match router.state().recover_from_journal().await {
            Ok(count) => {
                if count > 0 {
                    tracing::info!("Recovered {} params from journal", count);
                }
            }
            Err(e) => tracing::warn!("Journal recovery failed: {}", e),
        }
        // Retention for the SQLite and in-memory journals.
        let in_memory = config.journal.is_none();
        let defra = config.journal_backend == "defra" && !in_memory;
        if let Some(keep) = config.journal_retention.keep(in_memory).filter(|_| !defra) {
            crate::journal_retention::spawn(router.shared_state().2, keep);
        }
    }

    // Wire rules engine if configured
    #[cfg(feature = "rules")]
    let mut interval_rules: Vec<(String, u64)> = Vec::new();
    #[cfg(feature = "rules")]
    if let Some(ref rules_path) = config.rules {
        let json = std::fs::read_to_string(rules_path)
            .with_context(|| format!("Failed to read rules file {}", rules_path.display()))?;
        let rules = clasp_rules::parse_rules_file(&json)
            .with_context(|| format!("Failed to parse rules JSON from {}", rules_path.display()))?;
        let mut engine = clasp_rules::RulesEngine::new();
        for rule in &rules {
            if let clasp_rules::Trigger::OnInterval { seconds } = &rule.trigger {
                interval_rules.push((rule.id.clone(), *seconds));
            }
            engine
                .add_rule(rule.clone())
                .with_context(|| format!("Failed to add rule '{}'", rule.id))?;
        }
        tracing::info!("Rules engine: {} rule(s) from {}", rules.len(), rules_path.display());
        router = router.with_rules(engine);

        if !interval_rules.is_empty() {
            tracing::info!(
                "Rules: {} interval trigger(s) registered",
                interval_rules.len()
            );
        }
    }

    // Wire LensVM transforms if configured
    #[cfg(feature = "lens")]
    if let Some(ref lenses_path) = config.lenses {
        let json = std::fs::read_to_string(lenses_path)
            .with_context(|| format!("Failed to read lenses file {}", lenses_path.display()))?;

        let lens_configs: Vec<crate::lens::LensConfigEntry> = serde_json::from_str(&json)
            .with_context(|| format!("Failed to parse lenses JSON from {}", lenses_path.display()))?;

        let transform = Arc::new(crate::lens::LensTransformPipeline::from_configs(&lens_configs)?);
        tracing::info!("LensVM: {} transform(s) from {}", lens_configs.len(), lenses_path.display());
        router = router.with_transforms(transform);
    }

    // Set up write validation and snapshot filtering.
    // Explicit config.write_validator / .snapshot_filter (library API) takes precedence.
    // Otherwise, if app_config has rules, create rule-based validators.
    if let Some(validator) = config.write_validator {
        router.set_write_validator_arc(validator);
        tracing::info!("Custom write validator enabled (library override)");
    } else if let Some(ref ac) = config.app_config {
        if !ac.write_rules.is_empty() {
            let v = Arc::new(crate::app_config::RuleWriteValidator::new(ac.write_rules.clone()));
            router.set_write_validator_arc(v);
            tracing::info!("Rule-based write validator: {} rule(s) from app config", ac.write_rules.len());
        }
    }
    if let Some(filter) = config.snapshot_filter {
        router.set_snapshot_filter_arc(filter);
        tracing::info!("Custom snapshot filter enabled (library override)");
    } else if let Some(ref ac) = config.app_config {
        if !ac.snapshot_transforms.is_empty() || !ac.snapshot_visibility.is_empty() {
            let f = Arc::new(crate::app_config::RuleSnapshotFilter::new(
                ac.snapshot_transforms.clone(),
                ac.snapshot_visibility.clone(),
            ));
            router.set_snapshot_filter_arc(f);
            tracing::info!(
                "Rule-based snapshot filter: {} transform(s), {} visibility rule(s) from app config",
                ac.snapshot_transforms.len(),
                ac.snapshot_visibility.len()
            );
        }
    }

    // A local snapshot is per pod. In a cluster each pod would restore its own
    // copy and the pods would start out disagreeing.
    if config.persist.is_some() && config.nats_url.is_some() {
        tracing::warn!(
            "--persist is combined with --nats-url: every pod restores its own local snapshot, \
             so pods can start with different values and revisions for the same address and \
             stay diverged until each address is written again. For a cluster, drop --persist \
             and use shared state (--state-backend defra) instead."
        );
    }

    // Restore state from disk if --persist is set and file exists
    if let Some(ref persist_path) = config.persist {
        if persist_path.exists() {
            match std::fs::read_to_string(persist_path) {
                Ok(json) => match serde_json::from_str::<SnapshotMessage>(&json) {
                    Ok(snapshot) => {
                        let count = snapshot.params.len();
                        let writer = "restore".to_string();
                        for pv in snapshot.params {
                            let _ = router.state().set(
                                &pv.address,
                                pv.value,
                                &writer,
                                Some(pv.revision),
                                false,
                                false,
                                None,
                            );
                        }
                        tracing::info!("Restored {} params from {}", count, persist_path.display());
                    }
                    Err(e) => {
                        tracing::warn!("Failed to parse snapshot {}: {}", persist_path.display(), e);
                    }
                },
                Err(e) => {
                    tracing::warn!("Failed to read snapshot {}: {}", persist_path.display(), e);
                }
            }
        } else {
            tracing::info!("No existing snapshot at {}, starting fresh", persist_path.display());
        }
    }

    // The relay's token validator once auth is on, for other servers that
    // check tokens (rendezvous).
    #[cfg_attr(not(feature = "rendezvous"), allow(unused_mut, unused_variables, unused_assignments))]
    let mut auth_validator: Option<Arc<dyn clasp_core::security::TokenValidator>> = None;

    // Create shared validator and start auth HTTP server if enabled
    #[cfg(feature = "registry")]
    let mut entity_store: Option<Arc<dyn clasp_registry::EntityStore>> = None;

    if let Some(auth_port) = config.auth_port {
        let cpsk_validator = Arc::new(if config.token_ttl > 0 {
            tracing::info!("CPSK token default TTL: {}s", config.token_ttl);
            CpskValidator::with_default_ttl(Duration::from_secs(config.token_ttl))
        } else {
            CpskValidator::new()
        });

        // Bootstrap admin token if --admin-token is set
        if let Some(ref admin_token_path) = config.admin_token {
            let token = if admin_token_path.exists() {
                // Read existing token
                let t = std::fs::read_to_string(admin_token_path)
                    .with_context(|| format!("Failed to read admin token file {}", admin_token_path.display()))?
                    .trim()
                    .to_string();
                tracing::info!("Admin token loaded from {}", admin_token_path.display());
                t
            } else {
                // Generate new token and write to file
                let t = CpskValidator::generate_token();
                if let Some(parent) = admin_token_path.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("Failed to create directory for admin token: {}", parent.display()))?;
                }
                // Write with restrictive permissions atomically to avoid TOCTOU
                write_secret_file(admin_token_path, t.as_bytes())
                    .with_context(|| format!("Failed to write admin token to {}", admin_token_path.display()))?;
                tracing::info!("Admin token generated and saved to {}", admin_token_path.display());
                t
            };

            // Register admin token with admin:/** scope, no expiry
            use clasp_core::security::{Scope, TokenInfo};
            let scopes = vec![Scope::new(clasp_core::security::Action::Admin, "/**")
                .expect("valid admin scope")];
            let info = TokenInfo::new(token.clone(), scopes).with_subject("admin-bootstrap".to_string());
            cpsk_validator.register_without_default_ttl(token, info);
            tracing::info!("Admin bootstrap token registered with admin:/** scope");
        }

        let mut chain = ValidatorChain::new();
        chain.add(SharedValidator(Arc::clone(&cpsk_validator)));
        crate::cpsk::spawn_pruner(Arc::clone(&cpsk_validator), Duration::from_secs(60));

        // Signed tokens: issued by this pod's auth endpoints and accepted by
        // every pod that has the key.
        #[cfg(feature = "caps")]
        let token_signer = match &config.token_signing_key {
            Some(path) => {
                use crate::signed_token::{
                    read_signing_key, read_verifying_key, SignedTokenValidator, TokenSigner,
                };
                let signer = Arc::new(
                    TokenSigner::new(read_signing_key(path)?)
                        .with_audience(config.auth.token_audience.clone()),
                );
                let mut keys = vec![signer.verifying_key()];
                for p in &config.token_verify_key {
                    keys.push(read_verifying_key(p)?);
                }
                tracing::info!(
                    "Auth endpoints issue signed tokens ({} verifying key(s))",
                    keys.len()
                );
                chain.add(SignedTokenValidator::new(keys).with_audience(config.auth.token_audience.clone()));
                Some(signer)
            }
            None => None,
        };

        // Add capability token validator if trust anchors provided
        #[cfg(feature = "caps")]
        if !config.trust_anchor.is_empty() {
            let anchors: Vec<Vec<u8>> = config
                .trust_anchor
                .iter()
                .map(|p| {
                    crate::signed_token::read_verifying_key(p)
                        .map(|key| key.to_bytes().to_vec())
                        .with_context(|| format!("Invalid trust anchor file {}", p.display()))
                })
                .collect::<anyhow::Result<_>>()?;
            chain.add(clasp_caps::CapabilityValidator::new(anchors, config.cap_max_depth));
            tracing::info!(
                "Capability tokens: {} trust anchor(s), max depth {}",
                config.trust_anchor.len(),
                config.cap_max_depth
            );
        }

        // Add entity registry validator if configured
        #[cfg(feature = "registry")]
        if let Some(ref db_path) = config.registry_db {
            let store: Arc<dyn clasp_registry::EntityStore> = Arc::new(
                clasp_registry::SqliteEntityStore::open(
                    db_path
                        .to_str()
                        .expect("registry-db path must be valid UTF-8"),
                )
                .expect("Failed to open entity registry database"),
            );
            chain.add(
                clasp_registry::EntityValidator::new(Arc::clone(&store))
                    .with_max_token_age(config.auth.entity_token_max_age)
                    .with_audience(config.auth.token_audience.clone()),
            );
            entity_store = Some(store);
            tracing::info!("Entity registry: {}", db_path.display());
        }

        let chain = Arc::new(chain);
        router.set_validator(SharedValidator(Arc::clone(&chain)));
        #[cfg_attr(not(feature = "rendezvous"), allow(unused_assignments))]
        {
            auth_validator = Some(chain);
        }

        // Extract scope templates and rate limits from app config
        let scope_templates = config.app_config.as_ref().map(|ac| ac.scopes.clone());
        let rate_config = config
            .app_config
            .as_ref()
            .and_then(|ac| ac.rate_limits.clone())
            .unwrap_or_default();

        if let Some(templates) = &scope_templates {
            tracing::info!(
                "Auth scopes: {} template(s) from app config",
                templates.len()
            );
        }

        #[allow(unused_mut)]
        let mut auth_state = crate::auth::AuthState::new(
            &config.auth_db,
            Arc::clone(&cpsk_validator),
            scope_templates,
            rate_config,
        )
        .expect("Failed to initialize auth database")
        .with_token_lifetime(Duration::from_secs(config.token_ttl))
        .with_trusted_proxies(config.auth.trusted_proxies.clone())
        .with_endpoints(!config.auth.no_guest, !config.auth.no_register);
        #[cfg(feature = "caps")]
        if let Some(signer) = token_signer {
            auth_state = auth_state.with_signer(signer);
        }
        let auth_state = Arc::new(auth_state);
        #[allow(unused_mut)]
        let mut auth_app =
            crate::auth::auth_router(Arc::clone(&auth_state), config.cors_origin.as_deref());
        // Admin routes take the admin token. They listen on --admin-port
        // (127.0.0.1 by default), never on the public auth port.
        #[allow(unused_mut)]
        let mut admin_app = crate::auth::admin_router(auth_state);

        // Mount entity registry REST routes if configured
        #[cfg(feature = "registry")]
        if let Some(ref store) = entity_store {
            // Collect trust anchor public keys as hex strings for /api/trust-anchors
            #[cfg(feature = "caps")]
            let trust_anchor_hexes: Vec<String> = config
                .trust_anchor
                .iter()
                .filter_map(|p| crate::signed_token::read_verifying_key(p).ok())
                .map(|key| key.to_bytes().iter().map(|b| format!("{:02x}", b)).collect())
                .collect();
            #[cfg(not(feature = "caps"))]
            let trust_anchor_hexes: Vec<String> = Vec::new();

            let reg_state = Arc::new(
                crate::registry::RegistryState::new(
                    Arc::clone(store),
                    Arc::clone(&cpsk_validator),
                )
                .with_trust_anchors(trust_anchor_hexes, config.cap_max_depth)
            );
            auth_app = auth_app.merge(crate::registry::trust_anchors_router(Arc::clone(&reg_state)));
            admin_app = admin_app.merge(crate::registry::registry_router(reg_state));
            tracing::info!("Entity REST API: /api/entities on the admin port");
            tracing::info!("Trust anchors API mounted at /api/trust-anchors (public)");
        }

        // Mount journal query REST routes if journal is configured
        #[cfg(feature = "journal")]
        if let Some(ref journal) = journal_for_api {
            let journal_state = Arc::new(crate::journal_api::JournalApiState {
                journal: Arc::clone(journal),
                validator: Arc::clone(&cpsk_validator),
            });
            admin_app = admin_app.merge(crate::journal_api::journal_router(journal_state));
            tracing::info!("Journal REST API: /api/journal/* on the admin port");
        }

        let auth_addr: SocketAddr = format!("{}:{}", config.host, auth_port).parse()?;
        crate::http_serve::spawn("Auth HTTP", auth_addr, auth_app).await?;
        match config.listen.admin_port {
            Some(port) => {
                let addr = SocketAddr::new(config.listen.admin_host, port);
                crate::http_serve::spawn("Admin API", addr, admin_app).await?;
            }
            None => tracing::info!("Admin API off (no --admin-port)"),
        }
    }

    // Build multi-protocol configuration
    let mut protocols = Vec::new();

    // WebSocket (default)
    #[cfg(feature = "websocket")]
    let websocket_addr = if !config.no_websocket {
        let addr = format!("{}:{}", config.host, config.ws_port);
        tracing::info!("WebSocket: ws://{}", addr);
        protocols.push("WebSocket");
        Some(addr)
    } else {
        None
    };

    #[cfg(not(feature = "websocket"))]
    let websocket_addr: Option<String> = None;

    // QUIC
    #[cfg(feature = "quic")]
    let quic_config = if let Some(quic_port) = config.quic_port {
        let cert_path = config
            .cert
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("--cert required for QUIC"))?;
        let key_path = config
            .key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("--key required for QUIC"))?;

        // Load certificate and key
        let cert_pem = std::fs::read(cert_path)?;
        let key_pem = std::fs::read(key_path)?;

        // Parse PEM to DER
        let cert_der = rustls_pemfile::certs(&mut cert_pem.as_slice())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("No certificate found in PEM file"))?
            .to_vec();

        let key_der = rustls_pemfile::private_key(&mut key_pem.as_slice())?
            .ok_or_else(|| anyhow::anyhow!("No private key found in PEM file"))?
            .secret_der()
            .to_vec();

        let addr: SocketAddr = format!("{}:{}", config.host, quic_port).parse()?;
        tracing::info!("QUIC: {}", addr);
        protocols.push("QUIC");

        Some(clasp_router::QuicServerConfig {
            addr,
            cert: cert_der,
            key: key_der,
        })
    } else {
        None
    };

    #[cfg(not(feature = "quic"))]
    let _quic_config: Option<()> = None;

    // MQTT
    #[cfg(feature = "mqtt-server")]
    let mqtt_config = if let Some(mqtt_port) = config.mqtt_port {
        let addr = format!("{}:{}", config.host, mqtt_port);
        let scheme = if config.cert.is_some() && config.key.is_some() {
            "mqtts"
        } else {
            "mqtt"
        };
        tracing::info!("MQTT: {}://{} (namespace: {})", scheme, addr, config.mqtt_namespace);
        protocols.push("MQTT");

        Some(clasp_router::MqttServerConfig {
            bind_addr: addr,
            namespace: config.mqtt_namespace.clone(),
            require_auth: false,
            tls: config.cert.as_ref().zip(config.key.as_ref()).map(|(cert, key)| {
                clasp_router::adapters::TlsConfig {
                    cert_path: cert.to_string_lossy().into_owned(),
                    key_path: key.to_string_lossy().into_owned(),
                }
            }),
            max_clients: config.max_sessions,
            session_timeout_secs: config.session_timeout,
        })
    } else {
        None
    };

    #[cfg(not(feature = "mqtt-server"))]
    let _mqtt_config: Option<()> = None;

    // OSC
    #[cfg(feature = "osc-server")]
    let osc_config = if let Some(osc_port) = config.osc_port {
        let addr = format!("{}:{}", config.host, osc_port);
        tracing::info!("OSC: udp://{} (namespace: {})", addr, config.osc_namespace);
        protocols.push("OSC");

        Some(clasp_router::OscServerConfig {
            bind_addr: addr,
            namespace: config.osc_namespace.clone(),
            session_timeout_secs: 30,
            auto_subscribe: false,
            ..Default::default()
        })
    } else {
        None
    };

    #[cfg(not(feature = "osc-server"))]
    let _osc_config: Option<()> = None;

    if protocols.is_empty() {
        anyhow::bail!("No protocols enabled. Enable at least one of: WebSocket, QUIC, MQTT, OSC");
    }

    tracing::info!("Server name: {}", config.name);
    tracing::info!("Protocols: {}", protocols.join(", "));
    tracing::info!(
        "Max sessions: {}, Timeout: {}s",
        config.max_sessions,
        config.session_timeout
    );
    tracing::info!("Security: {:?}", if auth_enabled { "Authenticated" } else { "Open" });
    tracing::info!("Pod id: {}", router.pod_id());
    match config.nats_url {
        Some(ref url) => tracing::info!(
            "Signal bus: NATS at {} (auth: {}, cross-pod delivery enabled)",
            redact_url(url),
            nats_auth
        ),
        None => tracing::info!("Signal bus: in-process (single node; use --nats-url to cluster)"),
    }
    match config.redis_url {
        Some(ref url) => tracing::info!(
            "Presence: Redis at {} (ttl {}s, heartbeat {}s, cross-pod direct messages enabled)",
            redact_url(url),
            config.presence_ttl,
            config.presence_heartbeat
        ),
        None if config.nats_url.is_some() => tracing::info!(
            "Presence: none (direct messages reach sessions on this pod only; use --redis-url)"
        ),
        None => {}
    }
    if config.no_ttl {
        tracing::info!("TTL: disabled (unlimited parameter lifetime)");
    } else {
        tracing::info!("TTL: param={}s, signal={}s", config.param_ttl, config.signal_ttl);
    }
    tracing::info!("────────────────────────────────────────────────────────────────");

    // Create multi-protocol config
    let multi_config = MultiProtocolConfig {
        #[cfg(feature = "websocket")]
        websocket_addr,
        #[cfg(feature = "quic")]
        quic: quic_config,
        #[cfg(feature = "mqtt-server")]
        mqtt: mqtt_config,
        #[cfg(feature = "osc-server")]
        osc: osc_config,
    };

    // Log persistence config
    if let Some(ref persist_path) = config.persist {
        tracing::info!(
            "Persistence: {} (interval: {}s)",
            persist_path.display(),
            config.persist_interval
        );
    } else {
        tracing::info!("Persistence: disabled (use --persist <path> to enable)");
    }

    tracing::info!("Router initialized, accepting connections...");

    #[cfg(feature = "rendezvous")]
    crate::rendezvous::start(
        &config.host,
        config.rendezvous_port,
        config.rendezvous_ttl,
        auth_validator.clone(),
    )
    .await?;

    // Get shared state refs for persistence, rules, and federation tasks
    let (_, _, state_arc) = router.shared_state();

    // Spawn interval rule timer tasks
    #[cfg(feature = "rules")]
    if !interval_rules.is_empty() {
        if let Some(rules_engine) = router.rules_engine().cloned() {
            for (rule_id, seconds) in interval_rules {
                let engine = Arc::clone(&rules_engine);
                let state = Arc::clone(&state_arc);
                let deliverer = router.deliverer();
                tokio::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(seconds));
                    loop {
                        interval.tick().await;
                        let actions = engine.lock().evaluate_interval(
                            &rule_id,
                            |addr| state.get(addr),
                        );
                        if !actions.is_empty() {
                            deliverer.execute_rule_actions(actions);
                        }
                    }
                });
            }
        }
    }

    // Spawn background persistence task if --persist is set
    if let Some(ref path) = config.persist {
        let bg_state = Arc::clone(&state_arc);
        let bg_path = path.clone();
        let bg_interval = config.persist_interval;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(bg_interval));
            interval.tick().await; // skip first immediate tick
            loop {
                interval.tick().await;
                write_snapshot(&bg_state, &bg_path);
            }
        });
    }

    // Start federation leaf if configured
    #[cfg(feature = "federation")]
    if let Some(ref hub_url) = config.federation_hub {
        let fed_config = clasp_federation::FederationConfig {
            mode: clasp_federation::FederationMode::Leaf {
                hub_endpoint: hub_url.clone(),
            },
            router_id: config
                .federation_id
                .clone()
                .unwrap_or_else(|| {
                    // Generate a unique ID from CPSK token generator
                    let token = CpskValidator::generate_token();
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
        let fed_state = Arc::clone(&state_arc);
        let fed_deliverer = router.deliverer();
        tracing::info!(
            "Federation: leaf mode, hub={}, id={}, namespaces={:?}",
            hub_url,
            fed_config.router_id,
            fed_config.owned_namespaces
        );
        tokio::spawn(async move {
            crate::federation::run_federation_leaf(fed_config, fed_state, fed_deliverer).await;
        });
    }

    // Report cross-pod signals lost on this pod. A slow-consumer event means
    // the NATS client dropped a message because the router was not draining
    // the bus fast enough.
    #[cfg(feature = "nats")]
    if let Some(bus) = nats_bus.clone() {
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

    // Start health check server if configured
    let health_state = Arc::new(crate::health::HealthState::new());
    if let Some(health_port) = config.health_port {
        let health_addr = SocketAddr::new(config.listen.health_host, health_port);
        let app = crate::health::health_router(Arc::clone(&health_state));
        crate::http_serve::spawn("Health", health_addr, app).await?;
    }

    // Mark as ready
    health_state.ready.store(true, std::sync::atomic::Ordering::Relaxed);

    // Run serve_all alongside a shutdown signal listener
    let shutdown_state = Arc::clone(&state_arc);
    let persist_path_shutdown = config.persist.clone();
    let drain_timeout = config.drain_timeout;

    let serve = router.serve_all(multi_config);
    tokio::pin!(serve);

    tokio::select! {
        result = &mut serve => {
            result?;
        }
        _ = shutdown_signal() => {
            tracing::info!("Shutdown signal received, starting graceful drain...");

            // Mark as not ready so load balancers stop sending traffic
            health_state.ready.store(false, std::sync::atomic::Ordering::Relaxed);

            // Stop the router: the accept loops stop accepting and every
            // connection task closes its transport and tears its session down
            // (subscriptions, bus interest). Without this the process would
            // exit with sessions still registered.
            let open = router.session_count();
            tracing::info!(
                "Closing {} session(s) (drain timeout: {:?})...",
                open,
                drain_timeout
            );
            let drain_started = tokio::time::Instant::now();
            router.stop();

            // The drain timeout is an upper bound, not a fixed wait: leave as
            // soon as every session is gone.
            let remaining = wait_for_drain(|| router.session_count(), drain_timeout).await;
            if remaining == 0 {
                if open > 0 {
                    // A session leaves the table once its close is queued. Give
                    // the transport writers a moment to put the queued frames
                    // and the close on the wire before the runtime goes away.
                    let left = drain_timeout.saturating_sub(drain_started.elapsed());
                    tokio::time::sleep(CLOSE_FLUSH_GRACE.min(left)).await;
                }
                tracing::info!("Drained {} session(s) in {:?}", open, drain_started.elapsed());
            } else {
                tracing::warn!(
                    "Drain timeout ({:?}) reached with {} session(s) still open; exiting anyway",
                    drain_timeout,
                    remaining
                );
            }

            #[cfg(feature = "nats")]
            if let Some(ref bus) = nats_bus {
                tracing::info!(
                    "Signal bus: {} slow-consumer event(s) over this run",
                    bus.slow_consumer_events()
                );
            }

            // Write final snapshot
            if let Some(ref path) = persist_path_shutdown {
                tracing::info!("Writing final snapshot before exit...");
                write_snapshot(&shutdown_state, path);
            }

            tracing::info!("Shutdown complete");
        }
    }

    Ok(())
}

/// How often the drain loop checks whether the sessions are gone.
const DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Time given to the transport writers to flush queued frames and the close
/// after the last session left the table.
const CLOSE_FLUSH_GRACE: Duration = Duration::from_millis(100);

/// How often the slow-consumer counter of the signal bus is checked.
#[cfg(feature = "nats")]
const SLOW_CONSUMER_LOG_INTERVAL: Duration = Duration::from_secs(60);

/// Wait until `open_sessions` reports zero or `timeout` has passed, whichever
/// comes first. Returns the number of sessions still open.
async fn wait_for_drain(open_sessions: impl Fn() -> usize, timeout: Duration) -> usize {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let open = open_sessions();
        let now = tokio::time::Instant::now();
        if open == 0 || now >= deadline {
            return open;
        }
        tokio::time::sleep(DRAIN_POLL_INTERVAL.min(deadline - now)).await;
    }
}

/// Remove the userinfo part (`user:password@`) of a URL so it can be logged.
fn redact_url(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, url),
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let rest = match rest[..authority_end].rfind('@') {
        Some(at) => format!("***@{}", &rest[at + 1..]),
        None => rest.to_string(),
    };
    match scheme {
        Some(scheme) => format!("{}://{}", scheme, rest),
        None => rest,
    }
}

/// Name of the NATS auth method in use, for the startup banner.
fn nats_auth_label(config: &RelayConfig) -> &'static str {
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

/// Build the NATS client options from the `--nats-*` flags. The connection is
/// named after the pod id so it can be told apart in NATS monitoring.
#[cfg(feature = "nats")]
async fn nats_connect_options(
    config: &RelayConfig,
    pod_id: &str,
) -> Result<clasp_bus::async_nats::ConnectOptions> {
    let mut options = clasp_bus::async_nats::ConnectOptions::new().name(pod_id);

    // The NATS client ignores credentials written into the URL, so they are
    // passed on here. Validation has already refused them next to a flag.
    let url_credentials = config
        .nats_url
        .as_deref()
        .and_then(crate::config::nats_url_credentials);

    if let Some((user, password)) = url_credentials {
        options = match password {
            Some(password) => options.user_and_password(user, password),
            None => options.token(user),
        };
    } else if let (Some(user), Some(password)) = (&config.nats_user, &config.nats_password) {
        options = options.user_and_password(user.clone(), password.clone());
    } else if let Some(ref token) = config.nats_token {
        options = options.token(token.clone());
    } else if let Some(ref creds) = config.nats_creds {
        options = options
            .credentials_file(creds)
            .await
            .with_context(|| format!("Failed to read NATS credentials file {}", creds.display()))?;
    }

    if let Some(ref ca) = config.nats_tls_ca {
        if !ca.is_file() {
            anyhow::bail!("NATS CA certificate file {} not found", ca.display());
        }
        options = options.add_root_certificates(ca.clone());
    }
    if config.nats_require_tls {
        options = options.require_tls(true);
    }

    Ok(options)
}

/// Write a state snapshot atomically (write to .tmp then rename).
fn write_snapshot(state: &RouterState, path: &std::path::Path) {
    let snapshot = state.full_snapshot();
    let count = snapshot.params.len();
    match serde_json::to_string(&snapshot) {
        Ok(json) => {
            let tmp_path = path.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp_path, &json) {
                tracing::error!("Failed to write snapshot tmp: {}", e);
                return;
            }
            if let Err(e) = std::fs::rename(&tmp_path, path) {
                tracing::error!("Failed to rename snapshot: {}", e);
                return;
            }
            tracing::debug!("Snapshot: {} params, {} bytes", count, json.len());
        }
        Err(e) => {
            tracing::error!("Failed to serialize snapshot: {}", e);
        }
    }
}

/// Wait for SIGINT or SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut sigterm = signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to register SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        ctrl_c.await.ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn drain_returns_at_once_when_idle() {
        let started = tokio::time::Instant::now();
        let remaining = wait_for_drain(|| 0, Duration::from_secs(30)).await;
        assert_eq!(remaining, 0);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn drain_returns_as_soon_as_sessions_are_gone() {
        let open = Arc::new(AtomicUsize::new(3));
        let closer = Arc::clone(&open);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            closer.store(0, Ordering::SeqCst);
        });

        let started = tokio::time::Instant::now();
        let remaining =
            wait_for_drain(|| open.load(Ordering::SeqCst), Duration::from_secs(30)).await;
        assert_eq!(remaining, 0);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(250), "{waited:?}");
        assert!(waited < Duration::from_secs(1), "{waited:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn drain_gives_up_at_the_timeout() {
        let started = tokio::time::Instant::now();
        let remaining = wait_for_drain(|| 2, Duration::from_secs(5)).await;
        assert_eq!(remaining, 2);
        assert_eq!(started.elapsed(), Duration::from_secs(5));
    }

    #[test]
    fn redact_url_hides_credentials() {
        assert_eq!(redact_url("nats://nats:4222"), "nats://nats:4222");
        assert_eq!(redact_url("nats://user:pw@nats:4222"), "nats://***@nats:4222");
        assert_eq!(redact_url("tls://tok@nats:4222/x@y"), "tls://***@nats:4222/x@y");
        assert_eq!(redact_url("user:pw@nats:4222"), "***@nats:4222");
        assert_eq!(redact_url("nats:4222"), "nats:4222");
    }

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
