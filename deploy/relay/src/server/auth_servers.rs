//! With `--auth-port`: the token validators the router checks sessions
//! with, and the auth and admin HTTP servers.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clasp_core::security::{CpskValidator, TokenValidator, ValidatorChain};
use clasp_router::Router;

use crate::config::RelayConfig;
use crate::cpsk::{write_secret_file, SharedValidator};

/// The validators a session's token is checked against, in order, and what
/// the HTTP servers need from building them.
struct Validators {
    chain: ValidatorChain,
    /// Signs the tokens the auth endpoints issue, with `--token-signing-key`.
    #[cfg(feature = "caps")]
    signer: Option<Arc<crate::signed_token::TokenSigner>>,
    /// The entity registry, with `--registry-db`.
    #[cfg(feature = "registry")]
    entity_store: Option<Arc<dyn clasp_registry::EntityStore>>,
}

/// If `--auth-port` is set, give `router` the relay's token validators and
/// start the auth server (and the admin server, with `--admin-port`).
/// Returns the validators, for other servers that check tokens
/// (rendezvous), or `None` when auth is off.
pub(super) async fn start(
    router: &mut Router,
    config: &RelayConfig,
    #[cfg(feature = "journal")] journal: &super::journal::Journal,
    #[cfg(feature = "console")] console_keys: Option<&Arc<clasp_console::Keys>>,
    #[cfg(feature = "bridges")] bridge_tokens: Option<&Arc<clasp_bridge_host::BridgeTokens>>,
) -> Result<Option<Arc<dyn TokenValidator>>> {
    let Some(auth_port) = config.auth_port else {
        return Ok(None);
    };
    let cpsk_validator = Arc::new(if config.token_ttl > 0 {
        tracing::info!("CPSK token default TTL: {}s", config.token_ttl);
        CpskValidator::with_default_ttl(Duration::from_secs(config.token_ttl))
    } else {
        CpskValidator::new()
    });
    if let Some(ref admin_token_path) = config.admin_token {
        bootstrap_admin_token(&cpsk_validator, admin_token_path)?;
    }

    #[cfg_attr(not(any(feature = "console", feature = "bridges")), allow(unused_mut))]
    let mut validators = validators(config, &cpsk_validator)?;
    // Keys made in the console: a `ckey_` prefix of their own, checked
    // after CPSK tokens.
    #[cfg(feature = "console")]
    if let Some(keys) = console_keys {
        validators.chain.add(SharedValidator(Arc::clone(keys)));
    }
    // The relay's own bridges, each for its namespace: a `cbrg_` prefix.
    #[cfg(feature = "bridges")]
    if let Some(tokens) = bridge_tokens {
        validators.chain.add(SharedValidator(Arc::clone(tokens)));
    }
    let chain = Arc::new(validators.chain);
    router.set_validator(SharedValidator(Arc::clone(&chain)));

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
    .map_err(|e| anyhow::anyhow!("Failed to initialize auth database: {}", e))?
    .with_token_lifetime(Duration::from_secs(config.token_ttl))
    .with_trusted_proxies(config.auth.trusted_proxies.clone())
    .with_endpoints(!config.auth.no_guest, !config.auth.no_register);
    #[cfg(feature = "caps")]
    if let Some(signer) = validators.signer {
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
    if let Some(ref store) = validators.entity_store {
        // Collect trust anchor public keys as hex strings for /api/trust-anchors
        #[cfg(feature = "caps")]
        let trust_anchor_hexes: Vec<String> = config
            .trust_anchor
            .iter()
            .filter_map(|p| crate::signed_token::read_verifying_key(p).ok())
            .map(|key| {
                key.to_bytes()
                    .iter()
                    .map(|b| format!("{:02x}", b))
                    .collect()
            })
            .collect();
        #[cfg(not(feature = "caps"))]
        let trust_anchor_hexes: Vec<String> = Vec::new();

        let reg_state = Arc::new(
            crate::registry::RegistryState::new(Arc::clone(store), Arc::clone(&cpsk_validator))
                .with_trust_anchors(trust_anchor_hexes, config.cap_max_depth),
        );
        auth_app = auth_app.merge(crate::registry::trust_anchors_router(Arc::clone(
            &reg_state,
        )));
        admin_app = admin_app.merge(crate::registry::registry_router(reg_state));
        tracing::info!("Entity REST API: /api/entities on the admin port");
        tracing::info!("Trust anchors API mounted at /api/trust-anchors (public)");
    }

    // Mount journal query REST routes if journal is configured
    #[cfg(feature = "journal")]
    if let Some(journal) = journal {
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
    Ok(Some(chain))
}

/// Register the `--admin-token` file's token with `admin:/**` and no
/// expiry, generating the file (owner-only) if it does not exist.
fn bootstrap_admin_token(cpsk_validator: &CpskValidator, path: &std::path::Path) -> Result<()> {
    use clasp_core::security::{Action, Scope, TokenInfo};

    let token = if path.exists() {
        let t = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read admin token file {}", path.display()))?
            .trim()
            .to_string();
        // The validator takes only tokens with the CPSK prefix, so any other
        // text would load and then never be accepted (in 4.5 as well, which
        // started all the same).
        if !(t.len() > CpskValidator::PREFIX.len() && t.starts_with(CpskValidator::PREFIX)) {
            tracing::warn!(
                "{} does not hold a CLASP token ({}...), so there is no admin token, as in 4.5. \
                 Delete the file and the relay generates one",
                path.display(),
                CpskValidator::PREFIX
            );
            return Ok(());
        }
        tracing::info!("Admin token loaded from {}", path.display());
        t
    } else {
        let t = CpskValidator::generate_token();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!(
                    "Failed to create directory for admin token: {}",
                    parent.display()
                )
            })?;
        }
        // Write with restrictive permissions atomically to avoid TOCTOU
        write_secret_file(path, t.as_bytes())
            .with_context(|| format!("Failed to write admin token to {}", path.display()))?;
        tracing::info!("Admin token generated and saved to {}", path.display());
        t
    };

    let scopes = vec![Scope::new(Action::Admin, "/**").expect("valid admin scope")];
    let info = TokenInfo::new(token.clone(), scopes).with_subject("admin-bootstrap".to_string());
    cpsk_validator.register_without_default_ttl(token, info);
    tracing::info!("Admin bootstrap token registered with admin:/** scope");
    Ok(())
}

/// The validator chain: CPSK tokens first, then signed tokens, capability
/// tokens and entity tokens as configured.
fn validators(
    #[cfg_attr(
        not(any(feature = "caps", feature = "registry")),
        allow(unused_variables)
    )]
    config: &RelayConfig,
    cpsk_validator: &Arc<CpskValidator>,
) -> Result<Validators> {
    let mut chain = ValidatorChain::new();
    chain.add(SharedValidator(Arc::clone(cpsk_validator)));
    crate::cpsk::spawn_pruner(Arc::clone(cpsk_validator), Duration::from_secs(60));

    // Signed tokens: issued by this pod's auth endpoints and accepted by
    // every pod that has the key.
    #[cfg(feature = "caps")]
    let signer = match &config.token_signing_key {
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
            chain.add(
                SignedTokenValidator::new(keys).with_audience(config.auth.token_audience.clone()),
            );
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
        chain.add(clasp_caps::CapabilityValidator::new(
            anchors,
            config.cap_max_depth,
        ));
        tracing::info!(
            "Capability tokens: {} trust anchor(s), max depth {}",
            config.trust_anchor.len(),
            config.cap_max_depth
        );
    }

    // Add entity registry validator if configured
    #[cfg(feature = "registry")]
    let mut entity_store: Option<Arc<dyn clasp_registry::EntityStore>> = None;
    #[cfg(feature = "registry")]
    if let Some(ref db_path) = config.registry_db {
        let store: Arc<dyn clasp_registry::EntityStore> = Arc::new(
            clasp_registry::SqliteEntityStore::open(
                db_path
                    .to_str()
                    .context("--registry-db path must be valid UTF-8")?,
            )
            .map_err(|e| {
                anyhow::anyhow!(
                    "Failed to open entity registry database {}: {}",
                    db_path.display(),
                    e
                )
            })?,
        );
        chain.add(
            clasp_registry::EntityValidator::new(Arc::clone(&store))
                .with_max_token_age(config.auth.entity_token_max_age)
                .with_audience(config.auth.token_audience.clone()),
        );
        entity_store = Some(store);
        tracing::info!("Entity registry: {}", db_path.display());
    }

    Ok(Validators {
        chain,
        #[cfg(feature = "caps")]
        signer,
        #[cfg(feature = "registry")]
        entity_store,
    })
}
