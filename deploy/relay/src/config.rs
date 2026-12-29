//! CLI argument parsing and programmatic configuration for the CLASP relay server.
//!
//! Two configuration paths exist:
//! - [`Cli`]: `clap`-based argument parsing for the binary entrypoint.
//! - [`RelayConfig`]: Programmatic configuration for library consumers.
//!
//! The binary converts `Cli` -> `RelayConfig` via `TryFrom<Cli>`. Library users
//! construct `RelayConfig` directly (with [`Default`] providing sane defaults).

use clasp_router::{WriteValidator, SnapshotFilter};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod auth_args;
mod cli;
mod cluster_warnings;
mod console_args;
mod journal_args;
mod legacy;
mod listener_args;
mod nats_url;
mod preflight;
mod rate;
mod state_args;
mod state_backend;
mod startup_checks;
mod validate;
pub use auth_args::AuthArgs;
pub use cli::Cli;
pub use console_args::{ConsoleArgs, CONSOLE_DEFAULT_BIND};
pub use journal_args::JournalRetentionArgs;
pub use legacy::{APP_CONFIG_DIRS, NO_EXPIRY_TOKEN_TTL};
pub use listener_args::ListenerArgs;
pub use nats_url::{nats_url_credentials, redact_url};
pub use rate::RateArgs;
pub use state_args::StateLimitArgs;

#[cfg(feature = "rendezvous")]
pub use clasp_discovery::rendezvous::{RendezvousConfig, RendezvousServer};

// ---------------------------------------------------------------------------
// RelayConfig (library API)
// ---------------------------------------------------------------------------

/// Programmatic relay configuration for library consumers.
///
/// Construct with [`Default::default()`] for sane defaults, then override
/// individual fields. The binary entrypoint converts from [`Cli`] via
/// `RelayConfig::try_from(cli)`, which fails if `--app-config` cannot be
/// read or parsed.
///
/// # Example
///
/// ```rust,no_run
/// use clasp_relay::config::RelayConfig;
///
/// let config = RelayConfig {
///     ws_port: 9000,
///     auth_port: Some(9001),
///     ..Default::default()
/// };
/// ```
pub struct RelayConfig {
    // -- Network --
    pub ws_port: u16,
    pub host: String,
    pub name: String,
    pub auth_port: Option<u16>,
    pub auth_db: String,
    pub health_port: Option<u16>,
    pub no_websocket: bool,

    // -- QUIC --
    pub quic_port: Option<u16>,
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
    /// Serve WebSocket over TLS with `cert` and `key`.
    pub ws_tls: bool,
    /// Serve MQTT over TLS with `cert` and `key`.
    pub mqtt_tls: bool,

    // -- MQTT --
    pub mqtt_port: Option<u16>,
    pub mqtt_namespace: String,

    // -- OSC --
    pub osc_port: Option<u16>,
    pub osc_namespace: String,

    // -- Sessions --
    pub max_sessions: usize,
    pub max_queued_bytes: usize,
    pub max_queued_messages: usize,
    pub max_subscriptions: usize,
    pub session_timeout: u64,

    // -- TTL --
    pub no_ttl: bool,
    pub param_ttl: u64,
    pub signal_ttl: u64,

    // -- Rendezvous --
    pub rendezvous_port: u16,
    pub rendezvous_ttl: u64,

    // -- Persistence --
    pub persist: Option<PathBuf>,
    pub persist_interval: u64,

    // -- Auth --
    pub cors_origin: Option<String>,
    pub auth: AuthArgs,
    pub listen: ListenerArgs,
    pub rate: RateArgs,
    pub token_ttl: u64,
    /// Token recheck interval, seconds. 0 turns it off.
    pub token_recheck: u64,
    pub admin_token: Option<PathBuf>,

    // -- Journal --
    pub journal: Option<PathBuf>,
    pub journal_memory: bool,
    pub journal_backend: String,
    pub journal_retention: JournalRetentionArgs,
    pub defra_url: Option<String>,
    /// Parameter state backend: `memory` or `defra`.
    pub state_backend: String,
    pub state_limits: StateLimitArgs,

    // -- Cluster --
    /// Operator-chosen pod name. `None` generates one. Either way the id in
    /// use gets a per-start suffix; see [`boot_pod_id`].
    pub pod_id: Option<String>,
    /// NATS URL. `Some` enables the cross-pod signal bus.
    pub nats_url: Option<String>,
    pub nats_user: Option<String>,
    pub nats_password: Option<String>,
    pub nats_token: Option<String>,
    pub nats_creds: Option<PathBuf>,
    pub nats_tls_ca: Option<PathBuf>,
    pub nats_require_tls: bool,
    /// Seconds an event may wait while the NATS connection is down; `None`
    /// keeps the bus's default (5).
    pub nats_max_event_age: Option<u64>,
    pub max_bus_subjects: usize,
    pub no_bus_state_sync: bool,

    // -- Presence --
    /// Redis URL. `Some` enables cross-pod session presence.
    pub redis_url: Option<String>,
    /// Presence entry lifetime, seconds.
    pub presence_ttl: u64,
    /// Presence heartbeat interval, seconds.
    pub presence_heartbeat: u64,

    // -- Event replay --
    /// Patterns whose Events are logged. Empty turns the event log off.
    pub replay_patterns: Vec<String>,
    /// Oldest logged event kept, seconds.
    pub replay_max_age: u64,
    /// Most bytes of logged events kept.
    pub replay_max_bytes: u64,
    /// JetStream stream name; `None` is the default.
    pub replay_stream: Option<String>,
    /// JetStream stream replicas; `None` is one.
    pub replay_replicas: Option<usize>,

    // -- Capability Tokens --
    pub trust_anchor: Vec<PathBuf>,
    pub cap_max_depth: usize,

    // -- Signed Tokens --
    /// Key that signs tokens issued by --auth-port (None = CPSK tokens).
    pub token_signing_key: Option<PathBuf>,
    /// Further keys whose signed tokens are accepted.
    pub token_verify_key: Vec<PathBuf>,

    // -- Entity Registry --
    pub registry_db: Option<PathBuf>,

    // -- Rules --
    pub rules: Option<PathBuf>,

    // -- Bridges --
    /// The bridges file (`--bridges`); with the console on and none named,
    /// `bridges.json` in its data folder.
    pub bridges: Option<PathBuf>,

    // -- Lenses --
    pub lenses: Option<PathBuf>,

    // -- App Config --
    pub app_config: Option<crate::app_config::AppConfig>,
    /// The file `app_config` was read from, for the console to show and
    /// change. None when it was given through the library.
    pub app_config_path: Option<PathBuf>,

    // -- Federation --
    pub federation_hub: Option<String>,
    pub federation_id: Option<String>,
    pub federation_namespace: Vec<String>,
    pub federation_token: Option<String>,

    // -- Metrics --
    pub metrics_port: Option<u16>,

    // -- Shutdown --
    pub drain_timeout: Duration,
    /// The web console, off unless `console.console` is set.
    pub console: ConsoleArgs,

    // -- Injectable validators (library API) --
    /// Application-specific write validator. If `None`, no custom validation
    /// is applied beyond scope checks.
    pub write_validator: Option<Arc<dyn WriteValidator>>,
    /// Application-specific snapshot filter. If `None`, snapshots are
    /// delivered unfiltered.
    pub snapshot_filter: Option<Arc<dyn SnapshotFilter>>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            ws_port: 7330,
            host: "0.0.0.0".into(),
            name: "CLASP Relay".into(),
            auth_port: None,
            auth_db: "relay-auth.db".into(),
            health_port: None,
            no_websocket: false,
            quic_port: None,
            cert: None,
            key: None,
            ws_tls: false,
            mqtt_tls: false,
            mqtt_port: None,
            mqtt_namespace: "/mqtt".into(),
            osc_port: None,
            osc_namespace: "/osc".into(),
            max_sessions: 1000,
            max_queued_bytes: 1024 * 1024,
            max_queued_messages: 256,
            max_subscriptions: 1000,
            session_timeout: 300,
            no_ttl: false,
            param_ttl: 3600,
            signal_ttl: 3600,
            rendezvous_port: 0,
            rendezvous_ttl: 300,
            persist: None,
            persist_interval: 30,
            cors_origin: None,
            auth: AuthArgs::default(),
            listen: ListenerArgs::default(),
            rate: RateArgs::default(),
            token_ttl: 86400,
            token_recheck: 15,
            admin_token: None,
            journal: None,
            journal_memory: false,
            journal_backend: "sqlite".into(),
            journal_retention: JournalRetentionArgs::default(),
            defra_url: None,
            state_backend: "memory".into(),
            state_limits: StateLimitArgs::default(),
            pod_id: None,
            nats_url: None,
            nats_user: None,
            nats_password: None,
            nats_token: None,
            nats_creds: None,
            max_bus_subjects: 0,
            no_bus_state_sync: false,
            nats_tls_ca: None,
            nats_require_tls: false,
            nats_max_event_age: None,
            redis_url: None,
            presence_ttl: 30,
            presence_heartbeat: 15,
            replay_patterns: Vec::new(),
            replay_max_age: 600,
            replay_max_bytes: 64 * 1024 * 1024,
            replay_stream: None,
            replay_replicas: None,
            trust_anchor: Vec::new(),
            cap_max_depth: 5,
            token_signing_key: None,
            token_verify_key: Vec::new(),
            registry_db: None,
            rules: None,
            bridges: None,
            lenses: None,
            app_config: None,
            app_config_path: None,
            federation_hub: None,
            federation_id: None,
            federation_namespace: Vec::new(),
            federation_token: None,
            metrics_port: None,
            drain_timeout: Duration::from_secs(30),
            console: ConsoleArgs::default(),
            write_validator: None,
            snapshot_filter: None,
        }
    }
}

impl TryFrom<Cli> for RelayConfig {
    type Error = String;

    fn try_from(cli: Cli) -> Result<Self, String> {
        let app_config_path = cli.app_config.clone();

        let app_config = match app_config_path.as_ref() {
            Some(path) => Some(read_app_config(path)?),
            None => None,
        };

        Ok(Self {
            ws_port: cli.ws_port,
            host: cli.host,
            name: cli.name,
            auth_port: cli.auth_port,
            auth_db: cli.auth_db,
            health_port: cli.health_port,
            no_websocket: cli.no_websocket,
            quic_port: cli.quic_port,
            cert: cli.cert,
            key: cli.key,
            ws_tls: cli.ws_tls,
            mqtt_tls: cli.mqtt_tls,
            mqtt_port: cli.mqtt_port,
            mqtt_namespace: cli.mqtt_namespace,
            osc_port: cli.osc_port,
            osc_namespace: cli.osc_namespace,
            max_sessions: cli.max_sessions,
            max_queued_bytes: cli.max_queued_bytes,
            max_queued_messages: cli.max_queued_messages,
            max_subscriptions: cli.max_subscriptions,
            session_timeout: cli.session_timeout,
            no_ttl: cli.no_ttl,
            param_ttl: cli.param_ttl,
            signal_ttl: cli.signal_ttl,
            rendezvous_port: cli.rendezvous_port,
            rendezvous_ttl: cli.rendezvous_ttl,
            persist: cli.persist,
            persist_interval: cli.persist_interval,
            cors_origin: cli.cors_origin,
            auth: cli.auth,
            listen: cli.listen,
            rate: cli.rate,
            token_ttl: cli.token_ttl,
            token_recheck: cli.token_recheck,
            admin_token: cli.admin_token,
            journal: cli.journal,
            journal_memory: cli.journal_memory,
            journal_backend: cli.journal_backend,
            journal_retention: cli.journal_retention,
            defra_url: cli.defra_url,
            state_backend: cli.state_backend,
            state_limits: cli.state_limits,
            pod_id: cli.pod_id,
            nats_url: cli.nats_url,
            nats_user: cli.nats_user,
            nats_password: cli.nats_password,
            nats_token: cli.nats_token,
            nats_creds: cli.nats_creds,
            nats_tls_ca: cli.nats_tls_ca,
            max_bus_subjects: cli.max_bus_subjects,
            no_bus_state_sync: cli.no_bus_state_sync,
            nats_require_tls: cli.nats_require_tls,
            nats_max_event_age: cli.nats_max_event_age,
            redis_url: cli.redis_url,
            presence_ttl: cli.presence_ttl,
            presence_heartbeat: cli.presence_heartbeat,
            replay_patterns: cli.replay_pattern,
            replay_max_age: cli.replay_max_age,
            replay_max_bytes: cli.replay_max_bytes,
            replay_stream: cli.replay_stream,
            replay_replicas: cli.replay_replicas,
            trust_anchor: cli.trust_anchor,
            cap_max_depth: cli.cap_max_depth,
            token_signing_key: cli.token_signing_key,
            token_verify_key: cli.token_verify_key,
            registry_db: cli.registry_db,
            rules: cli.rules,
            bridges: cli.bridges,
            lenses: cli.lenses,
            app_config,
            app_config_path,
            federation_hub: cli.federation_hub,
            federation_id: cli.federation_id,
            federation_namespace: cli.federation_namespace,
            federation_token: cli.federation_token,
            metrics_port: cli.metrics_port,
            drain_timeout: Duration::from_secs(cli.drain_timeout),
            console: cli.console,
            // The binary sets chat-specific validators below in main.rs;
            // library consumers provide their own or leave as None.
            write_validator: None,
            snapshot_filter: None,
        })
    }
}

/// Parse a size: a number of bytes, or a number with a K, M or G suffix
/// (powers of 1024, case and a trailing B ignored).
pub fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim().to_ascii_uppercase();
    let t = t.strip_suffix('B').unwrap_or(&t);
    let (digits, unit) = match t.chars().last() {
        Some('K') => (&t[..t.len() - 1], 1u64 << 10),
        Some('M') => (&t[..t.len() - 1], 1 << 20),
        Some('G') => (&t[..t.len() - 1], 1 << 30),
        _ => (t, 1),
    };
    digits
        .trim()
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(|| format!("'{}' is not a size (examples: 1048576, 512K, 64M, 1G)", s))
}

/// Read and parse the app config at `path`.
fn read_app_config(path: &std::path::Path) -> Result<crate::app_config::AppConfig, String> {
    let json = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read app config {}: {}", path.display(), e))?;
    serde_json::from_str::<crate::app_config::AppConfig>(&json)
        .map_err(|e| format!("Failed to parse app config {}: {}", path.display(), e))
}

/// Build the pod id for this process start.
///
/// `base` is the operator's stable name for the pod (`--pod-id`), if any. The
/// result always ends in a fresh random component, so two starts never share
/// an id even when `base` is the same Kubernetes pod or StatefulSet name.
/// Peers key bus loop prevention, duplicate suppression and presence fencing
/// on the pod id, so a restarted process must not look like its predecessor.
///
/// Call this once per process and give the same string to the router and to
/// the signal bus.
pub fn boot_pod_id(base: Option<&str>) -> String {
    let random = uuid::Uuid::new_v4().simple().to_string();
    match base.map(str::trim).filter(|b| !b.is_empty()) {
        Some(base) => format!("{}-{}", base, &random[..8]),
        None => format!("relay-{}", &random[..16]),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "config/nats_args_tests.rs"]
mod nats_args_tests;
