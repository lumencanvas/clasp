//! CLI argument parsing and programmatic configuration for the CLASP relay server.
//!
//! Two configuration paths exist:
//! - [`Cli`]: `clap`-based argument parsing for the binary entrypoint.
//! - [`RelayConfig`]: Programmatic configuration for library consumers.
//!
//! The binary converts `Cli` -> `RelayConfig` via `From<Cli>`. Library users
//! construct `RelayConfig` directly (with [`Default`] providing sane defaults).

use clasp_router::{WriteValidator, SnapshotFilter};
use clap::Parser;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "rendezvous")]
pub use clasp_discovery::rendezvous::{RendezvousConfig, RendezvousServer};

// ---------------------------------------------------------------------------
// CLI (binary entrypoint)
// ---------------------------------------------------------------------------

#[derive(Parser)]
#[command(name = "clasp-relay")]
#[command(about = "CLASP Multi-Protocol Relay Server")]
#[command(version)]
pub struct Cli {
    /// WebSocket listen port (default: 7330)
    #[arg(short = 'p', long = "ws-port", alias = "port", default_value = "7330")]
    pub ws_port: u16,

    /// Listen host
    #[arg(long, default_value = "0.0.0.0")]
    pub host: String,

    /// Server name (shown in WELCOME)
    #[arg(short, long, default_value = "CLASP Relay")]
    pub name: String,

    /// Enable verbose logging
    #[arg(short, long)]
    pub verbose: bool,

    /// Auth HTTP server port (enables authentication)
    #[arg(long)]
    pub auth_port: Option<u16>,

    /// Auth database path
    #[arg(long, default_value = "relay-auth.db")]
    pub auth_db: String,

    /// QUIC listen port (enables QUIC transport, requires --cert and --key)
    #[arg(long)]
    pub quic_port: Option<u16>,

    /// MQTT listen port (enables MQTT server adapter)
    #[arg(long)]
    pub mqtt_port: Option<u16>,

    /// MQTT namespace prefix (default: /mqtt)
    #[arg(long, default_value = "/mqtt")]
    pub mqtt_namespace: String,

    /// OSC listen port (enables OSC server adapter)
    #[arg(long)]
    pub osc_port: Option<u16>,

    /// OSC namespace prefix (default: /osc)
    #[arg(long, default_value = "/osc")]
    pub osc_namespace: String,

    /// TLS certificate file (PEM format, for QUIC and MQTTS)
    #[arg(long)]
    pub cert: Option<PathBuf>,

    /// TLS private key file (PEM format, for QUIC and MQTTS)
    #[arg(long)]
    pub key: Option<PathBuf>,

    /// Maximum clients (0 = unlimited)
    #[arg(long, default_value = "1000")]
    pub max_sessions: usize,

    /// Maximum subscriptions per client (0 = unlimited). Past it, SUBSCRIBE
    /// is answered with ERROR 429.
    #[arg(long, default_value = "1000")]
    pub max_subscriptions: usize,

    /// Session timeout in seconds
    #[arg(long, default_value = "300")]
    pub session_timeout: u64,

    /// Disable WebSocket (use other protocols only)
    #[arg(long)]
    pub no_websocket: bool,

    /// Parameter TTL in seconds (0 = disabled, default: 3600 = 1 hour)
    /// Parameters not updated within this time will be automatically removed.
    #[arg(long, default_value = "3600")]
    pub param_ttl: u64,

    /// Signal TTL in seconds (0 = disabled, default: 3600 = 1 hour)
    /// Signal definitions not accessed within this time will be automatically removed.
    #[arg(long, default_value = "3600")]
    pub signal_ttl: u64,

    /// Disable all TTL expiration (parameters and signals persist indefinitely)
    #[arg(long)]
    pub no_ttl: bool,

    /// Rendezvous server port for WAN discovery (default: same as ws-port, serves /api/v1/*)
    /// Set to 0 to disable rendezvous server.
    #[arg(long, default_value = "7340")]
    pub rendezvous_port: u16,

    /// Rendezvous TTL in seconds (how long device registrations last)
    #[arg(long, default_value = "300")]
    pub rendezvous_ttl: u64,

    /// Path to state snapshot file (enables persistence across restarts)
    #[arg(long)]
    pub persist: Option<PathBuf>,

    /// Snapshot interval in seconds (default: 30)
    #[arg(long, default_value = "30")]
    pub persist_interval: u64,

    /// Allowed CORS origin(s) for the auth API (comma-separated).
    /// If not set, CORS is permissive (development only).
    #[arg(long)]
    pub cors_origin: Option<String>,

    // -- Journal --

    /// SQLite journal path for state persistence and replay
    #[arg(long)]
    pub journal: Option<PathBuf>,

    /// Use in-memory journal (ring buffer, no persistence)
    #[arg(long)]
    pub journal_memory: bool,

    /// Journal backend: sqlite (default) or defra
    #[arg(long = "journal-backend", default_value = "sqlite")]
    pub journal_backend: String,

    /// DefraDB GraphQL endpoint URL (required when --journal-backend=defra)
    #[arg(long = "defra-url")]
    pub defra_url: Option<String>,

    /// Parameter state backend: memory (default) or defra.
    /// `defra` stores parameter state durably in DefraDB at --defra-url so every
    /// pod of a cluster reads and writes the same state. Requires the
    /// `defra-state` feature.
    #[arg(long = "state-backend", default_value = "memory")]
    pub state_backend: String,

    // -- Cluster --

    /// Pod id: the identity of this relay process in a cluster.
    /// Default: a unique id generated at every process start. When set (for
    /// example to the Kubernetes pod name), a short random boot suffix is
    /// appended, so the id in use is `<pod-id>-<8 hex chars>`. The suffix is
    /// required for correctness: peers key signal-bus loop prevention and
    /// duplicate suppression on the pod id, and presence fencing keys session
    /// ownership on it, so a restarted pod that reused its previous id would be
    /// mistaken for its dead predecessor and have its signals dropped.
    #[arg(long = "pod-id", env = "POD_ID")]
    pub pod_id: Option<String>,

    /// NATS server URL (e.g. nats://nats:4222). Enables the cross-pod signal
    /// bus: signals published on one relay reach subscribers on every relay
    /// connected to the same NATS. Requires the `nats` feature. The bus is
    /// trusted, so NATS must be reachable by relay pods only, never by clients.
    /// A URL can carry credentials (`nats://user:pass@host`), so its env value
    /// is hidden in `--help`.
    #[arg(long = "nats-url", env = "NATS_URL", hide_env_values = true)]
    pub nats_url: Option<String>,

    /// NATS username (requires --nats-password).
    #[arg(long = "nats-user", env = "NATS_USER")]
    pub nats_user: Option<String>,

    /// NATS password (requires --nats-user). Command-line arguments are visible
    /// in `ps`; prefer the NATS_PASSWORD environment variable.
    #[arg(long = "nats-password", env = "NATS_PASSWORD", hide_env_values = true)]
    pub nats_password: Option<String>,

    /// NATS auth token. Command-line arguments are visible in `ps`; prefer the
    /// NATS_TOKEN environment variable.
    #[arg(long = "nats-token", env = "NATS_TOKEN", hide_env_values = true)]
    pub nats_token: Option<String>,

    /// NATS credentials file (.creds, JWT and NKey seed).
    #[arg(long = "nats-creds", env = "NATS_CREDS")]
    pub nats_creds: Option<PathBuf>,

    /// PEM file with the CA certificate(s) that signed the NATS server
    /// certificate, for a private CA.
    #[arg(long = "nats-tls-ca")]
    pub nats_tls_ca: Option<PathBuf>,

    /// Refuse to talk to NATS without TLS.
    #[arg(long = "nats-require-tls")]
    pub nats_require_tls: bool,

    /// Most distinct NATS subjects this pod subscribes to for its clients'
    /// subscriptions (0 = unlimited). Past it, a SUBSCRIBE to a pattern no
    /// client on this pod holds yet gets ERROR 429.
    #[arg(long = "max-bus-subjects", default_value = "0")]
    pub max_bus_subjects: usize,

    /// Do not fetch parameter values from other pods when this pod starts to
    /// need a NATS subject. Without the fetch, a client subscribing here gets
    /// only the values written while some client on this pod was subscribed.
    /// Off on its own with --state-backend defra, where pods share one store.
    #[arg(long = "no-bus-state-sync")]
    pub no_bus_state_sync: bool,

    // -- Presence --

    /// Redis URL for session presence (e.g. redis://redis:6379). Records which
    /// pod each session is connected to, so a direct message to a session on
    /// another pod (a P2P signal) is routed to that pod. Requires --nats-url
    /// and the `presence-redis` feature. A URL can carry a password; prefer the
    /// REDIS_URL environment variable over the command line.
    #[arg(long = "redis-url", env = "REDIS_URL", hide_env_values = true)]
    pub redis_url: Option<String>,

    /// Presence entry lifetime in seconds. A pod that dies without cleaning up
    /// stops being the owner of its sessions after this long.
    #[arg(long = "presence-ttl", default_value = "30")]
    pub presence_ttl: u64,

    /// Presence heartbeat interval in seconds. Must be shorter than
    /// --presence-ttl; half of it tolerates one missed beat.
    #[arg(long = "presence-heartbeat", default_value = "15")]
    pub presence_heartbeat: u64,

    // -- Event replay --

    /// Address pattern whose Events are logged for replay, repeatable (e.g.
    /// /chat/**). A client that subscribes with a resume cursor gets the
    /// logged events it missed while disconnected. On a single relay the log
    /// is in memory and lost on restart; with --nats-url it is a JetStream
    /// stream shared by every relay, so a client can resume on any of them.
    #[arg(long = "replay-pattern")]
    pub replay_pattern: Vec<String>,

    /// Oldest logged event kept, in seconds.
    #[arg(long = "replay-max-age", default_value = "600")]
    pub replay_max_age: u64,

    /// Most bytes of logged events kept: a number of bytes or a size with a
    /// K, M or G suffix (powers of 1024).
    #[arg(long = "replay-max-bytes", default_value = "64M", value_parser = parse_size)]
    pub replay_max_bytes: u64,

    /// JetStream stream that holds the log (needs --nats-url; default
    /// CLASP_EVENTS).
    #[arg(long = "replay-stream")]
    pub replay_stream: Option<String>,

    /// Replicas of the JetStream stream (needs --nats-url; default 1).
    #[arg(long = "replay-replicas")]
    pub replay_replicas: Option<usize>,

    // -- Capability Tokens --

    /// Trust anchor key file(s) for capability tokens, repeatable: the root
    /// public key as 32 raw bytes, or its signing key file (64 hex characters)
    #[arg(long = "trust-anchor")]
    pub trust_anchor: Vec<PathBuf>,

    /// Maximum delegation chain depth for capability tokens (default: 5)
    #[arg(long = "cap-max-depth", default_value = "5")]
    pub cap_max_depth: usize,

    // -- Signed Tokens --

    /// Ed25519 signing key file (64 hex characters, from `clasp key generate
    /// --out`). The --auth-port endpoints then issue signed tokens instead of
    /// CPSK tokens, and every pod started with the same key accepts them, so
    /// a client can log in on one pod and connect to another. Needs
    /// --auth-port and the `caps` feature.
    #[arg(long = "token-signing-key")]
    pub token_signing_key: Option<PathBuf>,

    /// Extra key file whose signed tokens are accepted (repeatable): a signing
    /// key file or a 32-byte public key. Use it to rotate keys: give pods the
    /// new --token-signing-key and the old key here until the old tokens
    /// have expired.
    #[arg(long = "token-verify-key")]
    pub token_verify_key: Vec<PathBuf>,

    // -- Entity Registry --

    /// SQLite database path for the entity registry
    #[arg(long = "registry-db")]
    pub registry_db: Option<PathBuf>,

    // -- Rules Engine --

    /// JSON file containing rule definitions
    #[arg(long)]
    pub rules: Option<PathBuf>,

    // -- LensVM Transforms --

    /// JSON file defining WASM lens transform mappings.
    /// Format: [{"address": "/sensors/*/temp", "wasm": "/path/to/lowpass.wasm", "params": {"alpha": 0.3}}]
    #[arg(long)]
    pub lenses: Option<PathBuf>,

    // -- App Config --

    /// JSON file defining scopes, write rules, and snapshot rules for the application.
    /// If not specified, auto-detects from /etc/clasp/ or ./config/ (single JSON file).
    #[arg(long = "app-config")]
    pub app_config: Option<PathBuf>,

    // -- Admin Bootstrap --

    /// Default TTL for CPSK tokens in seconds (0 = no default expiry).
    /// Tokens registered without an explicit expiry will expire after this duration.
    #[arg(long = "token-ttl", default_value = "86400")]
    pub token_ttl: u64,

    /// How often, in seconds, every connected session's token is validated
    /// again (0 = never). A session whose token now grants different scopes
    /// is closed; one whose token is revoked or unknown is closed when two
    /// checks in a row say so. Expiry does not wait for this: a session
    /// closes when its token expires.
    #[arg(long = "token-recheck", default_value = "15")]
    pub token_recheck: u64,

    /// Admin token file path. If the file exists, reads the token from it.
    /// If not, generates a new admin token and writes it to the file.
    /// The token is registered with admin:/** scope (no expiry).
    #[arg(long = "admin-token")]
    pub admin_token: Option<PathBuf>,

    // -- Federation --

    /// Hub WebSocket URL for federation leaf mode (e.g. ws://hub:7330)
    #[arg(long = "federation-hub")]
    pub federation_hub: Option<String>,

    /// Local router identity for federation
    #[arg(long = "federation-id")]
    pub federation_id: Option<String>,

    /// Namespace pattern(s) owned by this router (repeatable)
    #[arg(long = "federation-namespace")]
    pub federation_namespace: Vec<String>,

    /// Auth token to present to the federation hub
    #[arg(long = "federation-token")]
    pub federation_token: Option<String>,

    // -- Metrics --

    /// Prometheus metrics HTTP port (enables /metrics endpoint).
    /// Requires the `metrics` feature. Default: 9090.
    #[arg(long = "metrics-port")]
    pub metrics_port: Option<u16>,

    // -- Health --

    /// Health check HTTP port (enables /healthz and /readyz endpoints).
    #[arg(long = "health-port")]
    pub health_port: Option<u16>,

    /// Graceful shutdown drain timeout in seconds (default: 30).
    /// On SIGTERM or SIGINT the relay stops accepting, closes every session,
    /// and exits as soon as they are gone. This is the upper bound on that wait.
    #[arg(long = "drain-timeout", default_value = "30")]
    pub drain_timeout: u64,
}

// ---------------------------------------------------------------------------
// RelayConfig (library API)
// ---------------------------------------------------------------------------

/// Programmatic relay configuration for library consumers.
///
/// Construct with [`Default::default()`] for sane defaults, then override
/// individual fields. The binary entrypoint converts from [`Cli`] via
/// `RelayConfig::from(cli)`.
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

    // -- MQTT --
    pub mqtt_port: Option<u16>,
    pub mqtt_namespace: String,

    // -- OSC --
    pub osc_port: Option<u16>,
    pub osc_namespace: String,

    // -- Sessions --
    pub max_sessions: usize,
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
    pub token_ttl: u64,
    /// Token recheck interval, seconds. 0 turns it off.
    pub token_recheck: u64,
    pub admin_token: Option<PathBuf>,

    // -- Journal --
    pub journal: Option<PathBuf>,
    pub journal_memory: bool,
    pub journal_backend: String,
    pub defra_url: Option<String>,
    /// Parameter state backend: `memory` or `defra`.
    pub state_backend: String,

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

    // -- Lenses --
    pub lenses: Option<PathBuf>,

    // -- App Config --
    pub app_config: Option<crate::app_config::AppConfig>,

    // -- Federation --
    pub federation_hub: Option<String>,
    pub federation_id: Option<String>,
    pub federation_namespace: Vec<String>,
    pub federation_token: Option<String>,

    // -- Metrics --
    pub metrics_port: Option<u16>,

    // -- Shutdown --
    pub drain_timeout: Duration,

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
            mqtt_port: None,
            mqtt_namespace: "/mqtt".into(),
            osc_port: None,
            osc_namespace: "/osc".into(),
            max_sessions: 1000,
            max_subscriptions: 1000,
            session_timeout: 300,
            no_ttl: false,
            param_ttl: 3600,
            signal_ttl: 3600,
            rendezvous_port: 7340,
            rendezvous_ttl: 300,
            persist: None,
            persist_interval: 30,
            cors_origin: None,
            token_ttl: 86400,
            token_recheck: 15,
            admin_token: None,
            journal: None,
            journal_memory: false,
            journal_backend: "sqlite".into(),
            defra_url: None,
            state_backend: "memory".into(),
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
            lenses: None,
            app_config: None,
            federation_hub: None,
            federation_id: None,
            federation_namespace: Vec::new(),
            federation_token: None,
            metrics_port: None,
            drain_timeout: Duration::from_secs(30),
            write_validator: None,
            snapshot_filter: None,
        }
    }
}

impl From<Cli> for RelayConfig {
    fn from(cli: Cli) -> Self {
        // Resolve app config path: explicit flag or auto-detect from well-known locations
        let app_config_path = cli.app_config.clone().or_else(|| {
            for dir in &["/etc/clasp", "./config"] {
                let dir = std::path::Path::new(dir);
                if dir.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(dir) {
                        let jsons: Vec<_> = entries
                            .filter_map(|e| e.ok())
                            .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                            .collect();
                        if jsons.len() == 1 {
                            let path = jsons[0].path();
                            tracing::info!("Auto-detected app config: {}", path.display());
                            return Some(path);
                        } else if jsons.len() > 1 {
                            tracing::debug!(
                                "Multiple JSON files in {}, skipping auto-detect (use --app-config)",
                                dir.display()
                            );
                        }
                    }
                }
            }
            None
        });

        let app_config = app_config_path.as_ref().map(|path| {
            let json = std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("Failed to read app config {}: {}", path.display(), e));
            serde_json::from_str::<crate::app_config::AppConfig>(&json)
                .unwrap_or_else(|e| panic!("Failed to parse app config {}: {}", path.display(), e))
        });

        Self {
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
            mqtt_port: cli.mqtt_port,
            mqtt_namespace: cli.mqtt_namespace,
            osc_port: cli.osc_port,
            osc_namespace: cli.osc_namespace,
            max_sessions: cli.max_sessions,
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
            token_ttl: cli.token_ttl,
            token_recheck: cli.token_recheck,
            admin_token: cli.admin_token,
            journal: cli.journal,
            journal_memory: cli.journal_memory,
            journal_backend: cli.journal_backend,
            defra_url: cli.defra_url,
            state_backend: cli.state_backend,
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
            lenses: cli.lenses,
            app_config,
            federation_hub: cli.federation_hub,
            federation_id: cli.federation_id,
            federation_namespace: cli.federation_namespace,
            federation_token: cli.federation_token,
            metrics_port: cli.metrics_port,
            drain_timeout: Duration::from_secs(cli.drain_timeout),
            // The binary sets chat-specific validators below in main.rs;
            // library consumers provide their own or leave as None.
            write_validator: None,
            snapshot_filter: None,
        }
    }
}

impl RelayConfig {
    /// Check the cluster flags for combinations that cannot work, before
    /// anything connects. Returns a message naming the offending flags.
    pub fn validate_cluster(&self) -> Result<(), String> {
        match self.state_backend.as_str() {
            "memory" | "defra" => {}
            other => {
                return Err(format!(
                    "Unknown --state-backend '{}': expected 'memory' or 'defra'",
                    other
                ))
            }
        }

        if self.nats_user.is_some() != self.nats_password.is_some() {
            return Err("--nats-user and --nats-password must be given together".into());
        }

        let url_credentials = self
            .nats_url
            .as_deref()
            .and_then(nats_url_credentials)
            .map(|_| "credentials in --nats-url");
        let methods: Vec<&str> = [
            url_credentials,
            self.nats_user.as_ref().map(|_| "--nats-user/--nats-password"),
            self.nats_token.as_ref().map(|_| "--nats-token"),
            self.nats_creds.as_ref().map(|_| "--nats-creds"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if methods.len() > 1 {
            return Err(format!(
                "Choose one NATS auth method, got: {}",
                methods.join(", ")
            ));
        }

        if self.nats_url.is_none()
            && (!methods.is_empty() || self.nats_tls_ca.is_some() || self.nats_require_tls)
        {
            return Err("--nats-* options were given without --nats-url".into());
        }

        if self.token_signing_key.is_some() || !self.token_verify_key.is_empty() {
            if self.auth_port.is_none() {
                return Err(
                    "--token-signing-key and --token-verify-key need --auth-port".into(),
                );
            }
            if self.token_signing_key.is_none() {
                return Err("--token-verify-key needs --token-signing-key".into());
            }
            if !cfg!(feature = "caps") {
                return Err(
                    "--token-signing-key needs a relay built with the `caps` feature".into(),
                );
            }
        }

        for pattern in &self.replay_patterns {
            clasp_core::address::Pattern::compile(pattern)
                .map_err(|e| format!("Invalid --replay-pattern '{}': {}", pattern, e))?;
        }
        if self.replay_stream.is_some() || self.replay_replicas.is_some() {
            if self.replay_patterns.is_empty() {
                return Err("--replay-stream and --replay-replicas need --replay-pattern".into());
            }
            if self.nats_url.is_none() {
                return Err(
                    "--replay-stream and --replay-replicas need --nats-url: without it the event log is in memory"
                        .into(),
                );
            }
        }
        if !self.replay_patterns.is_empty() && (self.replay_max_age == 0 || self.replay_max_bytes == 0)
        {
            return Err("--replay-max-age and --replay-max-bytes must be above zero".into());
        }
        if self.replay_replicas == Some(0) {
            return Err("--replay-replicas must be at least 1".into());
        }

        if self.redis_url.is_some() {
            if self.nats_url.is_none() {
                return Err(
                    "--redis-url needs --nats-url: presence routes direct messages over the signal bus"
                        .into(),
                );
            }
            if self.presence_heartbeat == 0 || self.presence_heartbeat >= self.presence_ttl {
                return Err(format!(
                    "--presence-heartbeat ({}s) must be above zero and below --presence-ttl ({}s)",
                    self.presence_heartbeat, self.presence_ttl
                ));
            }
        }

        Ok(())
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

/// NATS credentials written into a server URL: `user:password@host` gives
/// a user and a password, `token@host` a token alone. Percent escapes are
/// decoded. `None` when the URL carries no userinfo.
///
/// The NATS client ignores userinfo in the URL, so the relay reads it here
/// and passes it on as an explicit auth method.
pub fn nats_url_credentials(url: &str) -> Option<(String, Option<String>)> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(percent_decode(password))),
        None => (userinfo, None),
    };
    Some((percent_decode(user), password))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(bytes[i + 1]) << 4 | hex(bytes[i + 2]));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::nats_url_credentials;

    #[test]
    fn nats_url_credentials_are_read_and_decoded() {
        assert_eq!(nats_url_credentials("nats://nats:4222"), None);
        assert_eq!(
            nats_url_credentials("nats://relay:p%40ss%3Aw@nats:4222"),
            Some(("relay".into(), Some("p@ss:w".into())))
        );
        assert_eq!(
            nats_url_credentials("tls://s3cret@nats:4222/x@y"),
            Some(("s3cret".into(), None))
        );
        assert_eq!(
            nats_url_credentials("relay:pw@nats"),
            Some(("relay".into(), Some("pw".into())))
        );
        assert_eq!(
            nats_url_credentials("nats://a:b%zz@n"),
            Some(("a".into(), Some("b%zz".into())))
        );
        assert_eq!(
            nats_url_credentials("nats://a:%\u{e9}x@n"),
            Some(("a".into(), Some("%\u{e9}x".into())))
        );
    }

    #[test]
    fn validate_cluster_rejects_url_credentials_with_an_auth_flag() {
        let config = super::RelayConfig {
            nats_url: Some("nats://relay:pw@nats:4222".into()),
            nats_token: Some("t".into()),
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("credentials in --nats-url"), "{err}");
    }

    use super::*;

    #[test]
    fn config_defaults_journal_backend_sqlite() {
        let config = RelayConfig::default();
        assert_eq!(config.journal_backend, "sqlite");
    }

    #[test]
    fn config_defaults_defra_url_none() {
        let config = RelayConfig::default();
        assert!(config.defra_url.is_none());
    }

    #[test]
    fn config_defaults_lenses_none() {
        let config = RelayConfig::default();
        assert!(config.lenses.is_none());
    }

    #[test]
    fn config_defaults_app_config_none() {
        let config = RelayConfig::default();
        assert!(config.app_config.is_none());
    }

    #[test]
    fn config_defaults_network() {
        let config = RelayConfig::default();
        assert_eq!(config.ws_port, 7330);
        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.name, "CLASP Relay");
        assert!(!config.no_websocket);
        assert!(config.auth_port.is_none());
        assert!(config.health_port.is_none());
    }

    #[test]
    fn config_defaults_sessions() {
        let config = RelayConfig::default();
        assert_eq!(config.max_sessions, 1000);
        assert_eq!(config.session_timeout, 300);
    }

    #[test]
    fn config_defaults_ttl() {
        let config = RelayConfig::default();
        assert!(!config.no_ttl);
        assert_eq!(config.param_ttl, 3600);
        assert_eq!(config.signal_ttl, 3600);
    }

    #[test]
    fn config_defaults_persistence() {
        let config = RelayConfig::default();
        assert!(config.persist.is_none());
        assert_eq!(config.persist_interval, 30);
        assert!(!config.journal_memory);
        assert!(config.journal.is_none());
    }

    #[test]
    fn config_defaults_federation() {
        let config = RelayConfig::default();
        assert!(config.federation_hub.is_none());
        assert!(config.federation_id.is_none());
        assert!(config.federation_namespace.is_empty());
        assert!(config.federation_token.is_none());
    }

    #[test]
    fn config_defaults_caps() {
        let config = RelayConfig::default();
        assert!(config.trust_anchor.is_empty());
        assert_eq!(config.cap_max_depth, 5);
    }

    #[test]
    fn config_defaults_rendezvous() {
        let config = RelayConfig::default();
        assert_eq!(config.rendezvous_port, 7340);
        assert_eq!(config.rendezvous_ttl, 300);
    }

    #[test]
    fn config_defaults_drain_timeout() {
        let config = RelayConfig::default();
        assert_eq!(config.drain_timeout, Duration::from_secs(30));
    }

    #[test]
    fn config_defaults_mqtt_osc_namespaces() {
        let config = RelayConfig::default();
        assert_eq!(config.mqtt_namespace, "/mqtt");
        assert_eq!(config.osc_namespace, "/osc");
        assert!(config.mqtt_port.is_none());
        assert!(config.osc_port.is_none());
    }

    #[test]
    fn config_defaults_no_validators() {
        let config = RelayConfig::default();
        assert!(config.write_validator.is_none());
        assert!(config.snapshot_filter.is_none());
    }

    #[test]
    fn config_override_fields() {
        let config = RelayConfig {
            ws_port: 9000,
            auth_port: Some(9001),
            journal_backend: "defra".into(),
            defra_url: Some("http://localhost:9181".into()),
            no_ttl: true,
            drain_timeout: Duration::from_secs(60),
            ..Default::default()
        };
        assert_eq!(config.ws_port, 9000);
        assert_eq!(config.auth_port, Some(9001));
        assert_eq!(config.journal_backend, "defra");
        assert_eq!(config.defra_url.as_deref(), Some("http://localhost:9181"));
        assert!(config.no_ttl);
        assert_eq!(config.drain_timeout, Duration::from_secs(60));
        // Other fields retain defaults
        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.max_sessions, 1000);
    }

    #[test]
    fn cli_parses_defaults() {
        let cli = Cli::parse_from(["clasp-relay"]);
        assert_eq!(cli.ws_port, 7330);
        assert_eq!(cli.host, "0.0.0.0");
        assert_eq!(cli.journal_backend, "sqlite");
        assert!(cli.defra_url.is_none());
        assert!(cli.lenses.is_none());
        assert!(!cli.verbose);
        assert!(!cli.no_websocket);
        assert!(!cli.no_ttl);
        assert_eq!(RelayConfig::from(cli).max_subscriptions, 1000);
    }

    /// The relay used to pass 100 here, which the router ignored in favor of
    /// a fixed 1000; the default keeps 1000 now that the router reads it.
    #[test]
    fn cli_parses_max_subscriptions() {
        let cli = Cli::parse_from(["clasp-relay", "--max-subscriptions", "5"]);
        assert_eq!(RelayConfig::from(cli).max_subscriptions, 5);
        let cli = Cli::parse_from(["clasp-relay"]);
        assert_eq!(RelayConfig::from(cli).max_bus_subjects, 0, "unlimited");
        let cli = Cli::parse_from(["clasp-relay", "--max-bus-subjects", "500"]);
        assert_eq!(RelayConfig::from(cli).max_bus_subjects, 500);
    }

    #[test]
    fn cli_parses_no_bus_state_sync() {
        let cli = Cli::parse_from(["clasp-relay"]);
        assert!(!RelayConfig::from(cli).no_bus_state_sync, "on by default");
        let cli = Cli::parse_from(["clasp-relay", "--no-bus-state-sync"]);
        assert!(RelayConfig::from(cli).no_bus_state_sync);
    }

    #[test]
    fn cli_parses_custom_ports() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--ws-port", "9000",
            "--auth-port", "9001",
            "--mqtt-port", "1883",
            "--osc-port", "9000",
        ]);
        assert_eq!(cli.ws_port, 9000);
        assert_eq!(cli.auth_port, Some(9001));
        assert_eq!(cli.mqtt_port, Some(1883));
        assert_eq!(cli.osc_port, Some(9000));
    }

    #[test]
    fn cli_parses_journal_backend_defra() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--journal-backend", "defra",
            "--defra-url", "http://defra:9181",
        ]);
        assert_eq!(cli.journal_backend, "defra");
        assert_eq!(cli.defra_url.as_deref(), Some("http://defra:9181"));
    }

    #[test]
    fn cli_parses_lenses_path() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--lenses", "/etc/clasp/lenses.json",
        ]);
        assert_eq!(cli.lenses, Some(PathBuf::from("/etc/clasp/lenses.json")));
    }

    #[test]
    fn cli_parses_federation_flags() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--federation-hub", "ws://hub:7330",
            "--federation-id", "leaf-1",
            "--federation-namespace", "/audio/**",
            "--federation-namespace", "/video/**",
            "--federation-token", "secret",
        ]);
        assert_eq!(cli.federation_hub.as_deref(), Some("ws://hub:7330"));
        assert_eq!(cli.federation_id.as_deref(), Some("leaf-1"));
        assert_eq!(cli.federation_namespace, vec!["/audio/**", "/video/**"]);
        assert_eq!(cli.federation_token.as_deref(), Some("secret"));
    }

    #[test]
    fn cli_parses_boolean_flags() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--verbose",
            "--no-websocket",
            "--no-ttl",
            "--journal-memory",
        ]);
        assert!(cli.verbose);
        assert!(cli.no_websocket);
        assert!(cli.no_ttl);
        assert!(cli.journal_memory);
    }

    #[test]
    fn cli_to_relay_config_preserves_fields() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--ws-port", "8000",
            "--name", "Test Relay",
            "--no-ttl",
            "--journal-backend", "defra",
            "--defra-url", "http://localhost:9181",
            "--drain-timeout", "60",
        ]);
        let config = RelayConfig::from(cli);
        assert_eq!(config.ws_port, 8000);
        assert_eq!(config.name, "Test Relay");
        assert!(config.no_ttl);
        assert_eq!(config.journal_backend, "defra");
        assert_eq!(config.defra_url.as_deref(), Some("http://localhost:9181"));
        assert_eq!(config.drain_timeout, Duration::from_secs(60));
    }

    #[test]
    fn cli_port_alias_works() {
        // --port is an alias for --ws-port
        let cli = Cli::parse_from(["clasp-relay", "--port", "9999"]);
        assert_eq!(cli.ws_port, 9999);
    }

    #[test]
    fn config_defaults_cluster() {
        let config = RelayConfig::default();
        assert_eq!(config.state_backend, "memory");
        assert!(config.pod_id.is_none());
        assert!(config.nats_url.is_none());
        assert!(config.nats_user.is_none());
        assert!(config.nats_password.is_none());
        assert!(config.nats_token.is_none());
        assert!(config.nats_creds.is_none());
        assert!(config.nats_tls_ca.is_none());
        assert!(!config.nats_require_tls);
        assert!(config.validate_cluster().is_ok());
    }

    #[test]
    fn cli_parses_cluster_flags() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--pod-id", "relay-0",
            "--nats-url", "nats://nats:4222",
            "--nats-user", "relay",
            "--nats-password", "secret",
            "--nats-tls-ca", "/etc/nats/ca.pem",
            "--nats-require-tls",
            "--state-backend", "defra",
        ]);
        let config = RelayConfig::from(cli);
        assert_eq!(config.pod_id.as_deref(), Some("relay-0"));
        assert_eq!(config.nats_url.as_deref(), Some("nats://nats:4222"));
        assert_eq!(config.nats_user.as_deref(), Some("relay"));
        assert_eq!(config.nats_password.as_deref(), Some("secret"));
        assert_eq!(config.nats_tls_ca, Some(PathBuf::from("/etc/nats/ca.pem")));
        assert!(config.nats_require_tls);
        assert_eq!(config.state_backend, "defra");
        assert!(config.validate_cluster().is_ok());
    }

    #[test]
    fn cli_parses_nats_token_and_creds() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--nats-url", "nats://nats:4222",
            "--nats-token", "t0ken",
        ]);
        assert_eq!(cli.nats_token.as_deref(), Some("t0ken"));

        let cli = Cli::parse_from([
            "clasp-relay",
            "--nats-url", "nats://nats:4222",
            "--nats-creds", "/etc/nats/relay.creds",
        ]);
        assert_eq!(cli.nats_creds, Some(PathBuf::from("/etc/nats/relay.creds")));
    }

    #[test]
    fn signed_token_flags_parse_and_need_auth_port() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--token-signing-key", "/etc/clasp/token.key",
            "--token-verify-key", "/etc/clasp/old.key",
            "--token-verify-key", "/etc/clasp/older.pub",
        ]);
        assert_eq!(cli.token_signing_key, Some(PathBuf::from("/etc/clasp/token.key")));
        assert_eq!(cli.token_verify_key.len(), 2);

        let no_auth = RelayConfig {
            token_signing_key: Some("/k".into()),
            ..Default::default()
        };
        assert!(no_auth.validate_cluster().unwrap_err().contains("--auth-port"));

        let verify_only = RelayConfig {
            auth_port: Some(7350),
            token_verify_key: vec!["/k".into()],
            ..Default::default()
        };
        assert!(verify_only
            .validate_cluster()
            .unwrap_err()
            .contains("needs --token-signing-key"));

        let ok = RelayConfig {
            auth_port: Some(7350),
            token_signing_key: Some("/k".into()),
            ..Default::default()
        };
        assert_eq!(ok.validate_cluster().is_ok(), cfg!(feature = "caps"));
    }

    #[test]
    fn validate_cluster_rejects_user_without_password() {
        let config = RelayConfig {
            nats_url: Some("nats://nats:4222".into()),
            nats_user: Some("relay".into()),
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("--nats-password"), "{err}");
    }

    #[test]
    fn validate_cluster_rejects_two_auth_methods() {
        let config = RelayConfig {
            nats_url: Some("nats://nats:4222".into()),
            nats_token: Some("t".into()),
            nats_creds: Some(PathBuf::from("/x.creds")),
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("--nats-token") && err.contains("--nats-creds"), "{err}");
    }

    #[test]
    fn validate_cluster_rejects_nats_options_without_url() {
        for config in [
            RelayConfig { nats_token: Some("t".into()), ..Default::default() },
            RelayConfig { nats_require_tls: true, ..Default::default() },
            RelayConfig { nats_tls_ca: Some(PathBuf::from("/ca.pem")), ..Default::default() },
        ] {
            let err = config.validate_cluster().unwrap_err();
            assert!(err.contains("--nats-url"), "{err}");
        }
    }

    #[test]
    fn validate_cluster_rejects_unknown_state_backend() {
        let config = RelayConfig {
            state_backend: "redis".into(),
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("redis"), "{err}");
    }

    #[test]
    fn cli_parses_presence_flags() {
        let cli = Cli::try_parse_from([
            "clasp-relay",
            "--nats-url",
            "nats://nats:4222",
            "--redis-url",
            "redis://redis:6379",
            "--presence-ttl",
            "20",
            "--presence-heartbeat",
            "5",
        ])
        .unwrap();
        let config = RelayConfig::from(cli);
        assert_eq!(config.redis_url.as_deref(), Some("redis://redis:6379"));
        assert_eq!(config.presence_ttl, 20);
        assert_eq!(config.presence_heartbeat, 5);
        config.validate_cluster().unwrap();
    }

    #[test]
    fn replay_flags_are_read() {
        let cli = Cli::parse_from([
            "clasp-relay",
            "--nats-url",
            "nats://nats:4222",
            "--replay-pattern",
            "/chat/**",
            "--replay-pattern",
            "/alerts/*",
            "--replay-max-age",
            "120",
            "--replay-max-bytes",
            "32M",
            "--replay-stream",
            "EVENTS",
            "--replay-replicas",
            "3",
        ]);
        let config = RelayConfig::from(cli);
        assert_eq!(config.replay_patterns, vec!["/chat/**", "/alerts/*"]);
        assert_eq!(config.replay_max_age, 120);
        assert_eq!(config.replay_max_bytes, 32 << 20);
        assert_eq!(config.replay_stream.as_deref(), Some("EVENTS"));
        assert_eq!(config.replay_replicas, Some(3));
        config.validate_cluster().unwrap();
    }

    #[test]
    fn replay_is_off_by_default() {
        let config = RelayConfig::from(Cli::parse_from(["clasp-relay"]));
        assert!(config.replay_patterns.is_empty());
        assert_eq!(config.replay_max_age, 600);
        assert_eq!(config.replay_max_bytes, 64 << 20);
        assert_eq!(config.replay_stream, None);
        assert_eq!(config.replay_replicas, None);
        assert_eq!(RelayConfig::default().replay_max_bytes, 64 << 20);
    }

    #[test]
    fn sizes_take_a_unit() {
        assert_eq!(parse_size("1048576"), Ok(1 << 20));
        assert_eq!(parse_size("512K"), Ok(512 << 10));
        assert_eq!(parse_size("64m"), Ok(64 << 20));
        assert_eq!(parse_size("2GB"), Ok(2 << 30));
        for bad in ["", "M", "1T", "-1", "1.5G", "99999999999999G"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn validate_cluster_checks_the_replay_flags() {
        let with = |f: &dyn Fn(&mut RelayConfig)| {
            let mut config = RelayConfig {
                replay_patterns: vec!["/chat/**".into()],
                ..Default::default()
            };
            f(&mut config);
            config.validate_cluster()
        };
        assert!(with(&|_| {}).is_ok(), "an in-memory log needs no NATS");
        let bad_pattern = with(&|c| c.replay_patterns = vec!["chat/**".into()]).unwrap_err();
        assert!(bad_pattern.contains("--replay-pattern"), "{bad_pattern}");
        let no_nats = with(&|c| c.replay_stream = Some("S".into())).unwrap_err();
        assert!(no_nats.contains("--nats-url"), "{no_nats}");
        let no_pattern = with(&|c| {
            c.replay_patterns.clear();
            c.replay_replicas = Some(3);
        })
        .unwrap_err();
        assert!(no_pattern.contains("--replay-pattern"), "{no_pattern}");
        let zero_age = with(&|c| c.replay_max_age = 0).unwrap_err();
        assert!(zero_age.contains("--replay-max-age"), "{zero_age}");
        let zero_replicas = with(&|c| {
            c.nats_url = Some("nats://nats:4222".into());
            c.replay_replicas = Some(0);
        })
        .unwrap_err();
        assert!(zero_replicas.contains("--replay-replicas"), "{zero_replicas}");
    }

    #[test]
    fn presence_defaults_are_off_with_a_30s_ttl() {
        let config = RelayConfig::default();
        assert!(config.redis_url.is_none());
        assert_eq!(config.presence_ttl, 30);
        assert_eq!(config.presence_heartbeat, 15);
    }

    #[test]
    fn validate_cluster_rejects_presence_without_a_bus() {
        let config = RelayConfig {
            redis_url: Some("redis://redis:6379".into()),
            ..Default::default()
        };
        let err = config.validate_cluster().unwrap_err();
        assert!(err.contains("--nats-url"), "{err}");
    }

    #[test]
    fn validate_cluster_rejects_a_heartbeat_not_below_the_ttl() {
        for heartbeat in [0, 30, 45] {
            let config = RelayConfig {
                nats_url: Some("nats://nats:4222".into()),
                redis_url: Some("redis://redis:6379".into()),
                presence_heartbeat: heartbeat,
                ..Default::default()
            };
            let err = config.validate_cluster().unwrap_err();
            assert!(err.contains("--presence-heartbeat"), "{heartbeat}: {err}");
        }
    }

    #[test]
    fn boot_pod_id_generated_is_unique_per_call() {
        let a = boot_pod_id(None);
        let b = boot_pod_id(None);
        assert!(a.starts_with("relay-"));
        assert_eq!(a.len(), "relay-".len() + 16);
        assert_ne!(a, b);
    }

    #[test]
    fn boot_pod_id_keeps_the_name_and_adds_a_boot_suffix() {
        let a = boot_pod_id(Some("clasp-relay-0"));
        let b = boot_pod_id(Some("clasp-relay-0"));
        assert!(a.starts_with("clasp-relay-0-"), "{a}");
        let suffix = &a["clasp-relay-0-".len()..];
        assert_eq!(suffix.len(), 8);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
        // The same stable name must never yield the same id twice: a restarted
        // pod has to look like a new pod to its peers.
        assert_ne!(a, b);
    }

    #[test]
    fn boot_pod_id_treats_a_blank_name_as_unset() {
        assert!(boot_pod_id(Some("")).starts_with("relay-"));
        assert!(boot_pod_id(Some("  ")).starts_with("relay-"));
    }
}
