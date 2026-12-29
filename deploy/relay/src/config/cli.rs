//! The command line of the `clasp-relay` binary. It converts to a
//! [`RelayConfig`](super::RelayConfig) with `TryFrom`.

use clap::Parser;
use std::path::PathBuf;

use super::*;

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

    /// TLS certificate file (PEM format, for QUIC, --mqtt-tls and --ws-tls)
    #[arg(long)]
    pub cert: Option<PathBuf>,

    /// TLS private key file (PEM format, for QUIC, --mqtt-tls and --ws-tls)
    #[arg(long)]
    pub key: Option<PathBuf>,

    /// Serve WebSocket over TLS (wss://) on --ws-port with --cert and --key,
    /// without a proxy in front. A plain HTTP request to the port (a load
    /// balancer's probe) is still answered with 200.
    #[arg(long = "ws-tls")]
    pub ws_tls: bool,

    /// Serve MQTT over TLS (MQTTS) on --mqtt-port with --cert and --key.
    /// Without it MQTT is plaintext, as in 4.5, where --cert and --key were
    /// for QUIC only.
    #[arg(long = "mqtt-tls")]
    pub mqtt_tls: bool,

    /// Maximum clients (0 = unlimited)
    #[arg(long, default_value = "1000")]
    pub max_sessions: usize,

    /// Bytes of droppable messages (params, events, streams) queued for one
    /// WebSocket client before its drop policy applies. A client reading
    /// slower than it is sent loses best-effort messages past this and is
    /// told so with ERROR 503. Raise it for a few heavy subscribers (a
    /// collector of many publishers); memory per slow client grows with it.
    /// At least 65536.
    #[arg(long, default_value = "1048576")]
    pub max_queued_bytes: usize,

    /// Messages queued for one WebSocket client before its drop policy
    /// applies, whatever their size. Small messages reach this long before
    /// `--max-queued-bytes`, so a client that takes bursts of events needs
    /// both raised. At least 16.
    #[arg(long, default_value = "256")]
    pub max_queued_messages: usize,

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

    /// Rendezvous server port for WAN discovery (serves /api/v1/*). Off
    /// (0) unless set; 7340 is the usual port. With --auth-port, registering
    /// and discovering need a token.
    #[arg(long, default_value = "0")]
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

    #[command(flatten)]
    pub auth: AuthArgs,

    #[command(flatten)]
    pub listen: ListenerArgs,

    #[command(flatten)]
    pub rate: RateArgs,

    #[command(flatten)]
    pub console: ConsoleArgs,

    // -- Journal --
    /// SQLite journal path for state persistence and replay
    #[arg(long)]
    pub journal: Option<PathBuf>,

    /// Keep the journal in memory (an in-memory SQLite database), lost on restart
    #[arg(long)]
    pub journal_memory: bool,

    /// Journal backend: sqlite (default) or defra
    #[arg(long = "journal-backend", default_value = "sqlite")]
    pub journal_backend: String,

    #[command(flatten)]
    pub journal_retention: JournalRetentionArgs,

    /// DefraDB GraphQL endpoint URL for --journal-backend defra and
    /// --state-backend defra (default http://localhost:9181)
    #[arg(long = "defra-url")]
    pub defra_url: Option<String>,

    /// Parameter state backend: memory (default), defra or kv.
    /// `defra` stores parameter state durably in DefraDB at --defra-url so every
    /// pod of a cluster reads and writes the same state. Requires the
    /// `defra-state` feature. `kv` keeps it in NATS JetStream key-value buckets
    /// (needs --nats-url, NATS 2.11+, the `nats` feature).
    #[arg(long = "state-backend", default_value = "memory")]
    pub state_backend: String,

    #[command(flatten)]
    pub state_limits: StateLimitArgs,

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

    /// NATS server URL (e.g. nats://nats:4222), or several separated by
    /// commas. Enables the cross-pod signal bus: signals published on one
    /// relay reach subscribers on every relay connected to the same NATS.
    /// Requires the `nats` feature. The bus is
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

    /// While this pod's NATS connection is down, how many seconds an event
    /// may wait to be sent once it is back; older ones are dropped. Params
    /// are sent as their latest value per address, and stream and gesture
    /// samples are dropped. Default 5.
    #[arg(
        long = "nats-max-event-age",
        value_name = "SECS",
        value_parser = clap::value_parser!(u64).range(1..=3600)
    )]
    pub nats_max_event_age: Option<u64>,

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
    /// pod each session is connected to, so a P2P signal to a session on a
    /// crashed pod gets a 404 at once. P2P signals cross pods over NATS
    /// without it. Requires --nats-url and the `presence-redis` feature. A URL can carry a password; prefer the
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

    // -- Bridges --
    /// JSON file of protocol bridges the relay runs against itself: OSC,
    /// Art-Net, sACN, DMX, MQTT and more on this machine's network and
    /// ports. The console's Bridges page writes it. With --console and no
    /// file named, the console's data folder keeps them
    #[arg(long)]
    pub bridges: Option<PathBuf>,

    // -- LensVM Transforms --
    /// JSON file defining WASM lens transform mappings.
    /// Format: [{"address": "/sensors/*/temp", "wasm": "/path/to/lowpass.wasm", "params": {"alpha": 0.3}}]
    #[arg(long)]
    pub lenses: Option<PathBuf>,

    // -- App Config --
    /// JSON file defining scopes, write rules, and snapshot rules for the
    /// application. Without it the relay uses the one JSON file in
    /// /etc/clasp, or else ./config, as 4.5 did, with a deprecation warning.
    #[arg(long = "app-config")]
    pub app_config: Option<PathBuf>,

    // -- Admin Bootstrap --
    /// Lifetime in seconds of the tokens the auth server issues, and the
    /// expiry of a CPSK token registered without one. At least 1 with
    /// --auth-port: every token expires.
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
    /// Prometheus metrics HTTP port: serves /metrics when set, off by
    /// default. Requires the `metrics` feature.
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
