//! # CLASP Console
//!
//! A web console for a running CLASP router: who is connected and what
//! they may do, what the address space holds, the signals crossing it live,
//! and the program's settings, plus the people who may use the console and
//! a record of what they changed.
//!
//! It is off unless the program hosting the router turns it on. A relay
//! does so with `--console`; an application embedding a router builds a
//! [`Console`] from [`Router::admin`](clasp_router::Router::admin):
//!
//! ```no_run
//! # async fn run(router: clasp_router::Router) -> Result<(), String> {
//! let config = clasp_console::ConsoleConfig::new("/var/lib/clasp/console");
//! let console = clasp_console::Console::new(config, router.admin(), Default::default())?;
//! if let Some(link) = console.setup_link() {
//!     println!("Finish setting up the console at {link}");
//! }
//! console.serve().await.map_err(|e| e.to_string())
//! # }
//! ```
//!
//! ## Security
//!
//! - It listens on loopback unless told otherwise, and refuses a public
//!   address over plain HTTP without `insecure`.
//! - There is no default password. The first admin is made through a
//!   one-time setup link printed at start (see [`setup`]), or from a
//!   password file.
//! - Passwords are stored as Argon2id. Failed sign-ins slow down the
//!   address they come from and lock an account after many in a row.
//! - Sign-ins are random tokens in an HttpOnly, SameSite=Strict cookie,
//!   kept only as hashes, ending after 30 idle minutes or 12 hours.
//! - Every change is checked against the caller's role and the request's
//!   origin, and written to a hash-chained audit log.
//! - Requests naming a host the console does not answer to are refused.

pub mod accounts;
pub mod actions;
pub mod api_keys;
pub mod app_host;
pub mod audit;
pub mod bridges_host;
mod checks;
pub mod config;
pub mod config_host;
pub mod diagnostics_host;
pub mod federation_host;
mod files;
mod history;
pub mod history_host;
pub mod host;
mod http;
pub mod keys;
pub mod namespaces;
pub mod password;
mod process;
pub mod reach;
mod redact;
mod refused;
mod secret;
pub mod setup;
mod signins;
mod throttle;
pub mod users;

use std::sync::{Arc, RwLock};

use clasp_router::RouterAdmin;

pub use accounts::{reset_password, AccountError, Accounts, PersonChange};
pub use actions::Action;
pub use app_host::{AppView, CheckVerdict, HostAppConfig, TriedWrite};
pub use bridges_host::{BridgeCheck, BridgeView, HostBridges};
pub use config::{ConsoleConfig, DEFAULT_BIND};
pub use config_host::{Change, Changes, Checked, HostConfig, Outcome};
pub use diagnostics_host::{Check, CheckState, HostDiagnostics, LogLevel, LogLine};
pub use federation_host::{HostFederation, LeafLink};
pub use history_host::{
    Answer, HistoryEntry, HistoryFacts, HistoryPage, HistoryQuery, HostHistory, StateAt,
};
pub use host::{Feature, HostInfo, Lens, Listener, Note, Setting};
pub use keys::Keys;
pub use users::Role;

/// A console for one router. Cheap to clone.
#[derive(Clone)]
pub struct Console {
    state: Arc<State>,
}

pub(crate) struct State {
    pub(crate) config: ConsoleConfig,
    pub(crate) router: RouterAdmin,
    pub(crate) host: RwLock<HostInfo>,
    pub(crate) accounts: Accounts,
    /// Keys scripts call the console's API with.
    pub(crate) api_keys: api_keys::ApiKeys,
    pub(crate) history: history::History,
    /// Refusals by code and minute, sampled with the history.
    pub(crate) refused: refused::Refused,
    /// Taps open, by the person who opened them.
    pub(crate) taps: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    /// The keys the console makes, when the host checks them (see
    /// [`Console::use_keys`]).
    pub(crate) keys: RwLock<Option<Arc<Keys>>>,
    /// Where rule changes are written, when the host has a rules file.
    pub(crate) rules_file: RwLock<Option<std::path::PathBuf>>,
    /// The LensVM transforms the host loaded, in the order they apply.
    pub(crate) lenses: RwLock<Vec<Lens>>,
    /// The host's settings, when the console may change them.
    pub(crate) config_host: RwLock<Option<Arc<dyn HostConfig>>>,
    pub(crate) bridges: RwLock<Option<Arc<dyn HostBridges>>>,
    pub(crate) record: RwLock<Option<Arc<dyn HostHistory>>>,
    pub(crate) app: RwLock<Option<Arc<dyn HostAppConfig>>>,
    pub(crate) federation: RwLock<Option<Arc<dyn HostFederation>>>,
    pub(crate) diagnostics: RwLock<Option<Arc<dyn HostDiagnostics>>>,
    setup_token: RwLock<Option<String>>,
    /// Held while the console runs, so a password reset from the command
    /// line cannot be overwritten by it (see `files::hold`).
    _held: std::fs::File,
}

impl Console {
    /// Open the console's data directory and make sure someone can become
    /// admin. Does not listen yet: see [`serve`](Self::serve), or mount
    /// [`routes`](Self::routes) in a server of your own.
    pub fn new(config: ConsoleConfig, router: RouterAdmin, host: HostInfo) -> Result<Self, String> {
        config.check()?;
        files::private_dir(&config.data_dir)
            .map_err(|e| format!("could not open {}: {e}", config.data_dir.display()))?;
        let held = files::hold(&config.data_dir)?.ok_or_else(|| {
            format!(
                "another console is using {}: give each relay or router its own data directory",
                config.data_dir.display()
            )
        })?;
        let accounts = Accounts::open(&config.data_dir)?;
        let api_keys = api_keys::ApiKeys::open(&config.data_dir)?;
        // People signed in before a restart from the console stay signed in.
        accounts
            .signins
            .take_carried(&config.data_dir.join(http::CARRY));
        let password = match &config.admin_password_file {
            Some(path) if !accounts.users.has_ready_admin() => Some(
                std::fs::read_to_string(path)
                    .map_err(|e| format!("could not read {}: {e}", path.display()))?
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
            ),
            _ => None,
        };
        let token = accounts.bootstrap(&config.admin_name, password.as_deref())?;
        Ok(Self {
            state: Arc::new(State {
                config,
                router,
                host: RwLock::new(host),
                accounts,
                api_keys,
                history: history::History::default(),
                refused: Default::default(),
                taps: Default::default(),
                keys: RwLock::new(None),
                rules_file: RwLock::new(None),
                lenses: RwLock::new(Vec::new()),
                config_host: RwLock::new(None),
                bridges: RwLock::new(None),
                record: RwLock::new(None),
                app: RwLock::new(None),
                federation: RwLock::new(None),
                diagnostics: RwLock::new(None),
                setup_token: RwLock::new(token),
                _held: held,
            }),
        })
    }

    /// The one-time link that makes the first admin, while no admin exists.
    /// Give it only to the person who should become admin. Returned once:
    /// the console keeps only the token's hash after this.
    pub fn setup_link(&self) -> Option<String> {
        let token = self.state.setup_token.write().unwrap().take()?;
        if !self.state.accounts.setup_pending() {
            return None;
        }
        Some(format!("http://{}/setup#{token}", self.state.config.bind))
    }

    /// Where the setup token is also written, owner-only.
    pub fn setup_token_path(&self) -> std::path::PathBuf {
        self.state.accounts.setup.path().to_path_buf()
    }

    /// Let people make and revoke keys for clients. Pass the same store
    /// the router's validator chain checks, opened on this console's data
    /// directory with [`Keys::open`]; without it the Access page says keys
    /// are not available.
    pub fn use_keys(&self, keys: Arc<Keys>) {
        *self.state.keys.write().unwrap() = Some(keys);
    }

    /// Write rule changes made in the console to `path`, the rules file
    /// the host loaded at start, so they outlast a restart. Without it
    /// changes are live only until the host restarts, and the page says so.
    pub fn use_rules_file(&self, path: impl Into<std::path::PathBuf>) {
        *self.state.rules_file.write().unwrap() = Some(path.into());
    }

    /// Let admins change the host's settings from the console. Without it
    /// the settings page shows them only.
    pub fn use_config(&self, host: Arc<dyn HostConfig>) {
        *self.state.config_host.write().unwrap() = Some(host);
    }

    /// Manage the bridges `host` runs from the Bridges page.
    pub fn use_bridges(&self, host: Arc<dyn HostBridges>) {
        *self.state.bridges.write().unwrap() = Some(host);
    }

    /// Search the record of writes `host` keeps, on the Replay and history page.
    pub fn use_history(&self, host: Arc<dyn HostHistory>) {
        *self.state.record.write().unwrap() = Some(host);
    }

    /// Show `host`'s app config on the App rules page, try writes against
    /// it, and let an admin give it a new one.
    pub fn use_app_config(&self, host: Arc<dyn HostAppConfig>) {
        *self.state.app.write().unwrap() = Some(host);
    }

    /// Show how `host`'s link to its federation hub is doing.
    pub fn use_federation(&self, host: Arc<dyn HostFederation>) {
        *self.state.federation.write().unwrap() = Some(host);
    }

    /// Run `host`'s health checks on the Diagnostics page, and show its
    /// log level, metrics and recent warnings.
    pub fn use_diagnostics(&self, host: Arc<dyn HostDiagnostics>) {
        *self.state.diagnostics.write().unwrap() = Some(host);
    }

    /// Write down the sign-ins in effect, for the console's next start on
    /// the same data folder to take back (once, within two minutes). A host
    /// that restarts itself calls this just before, so no one is signed out.
    pub fn carry_sign_ins(&self) -> std::io::Result<()> {
        let path = self.state.config.data_dir.join(http::CARRY);
        self.state.accounts.signins.carry(&path)
    }

    /// Show the LensVM transforms the host loaded, in the order they apply.
    pub fn use_lenses(&self, lenses: Vec<Lens>) {
        *self.state.lenses.write().unwrap() = lenses;
    }

    /// Replace what the console shows about its host program.
    pub fn set_host(&self, host: HostInfo) {
        *self.state.host.write().unwrap() = host;
    }

    /// The console's pages and API, to mount at `/` in a server of your
    /// own. The caller must pass the peer address as
    /// `ConnectInfo<SocketAddr>`, as [`serve`](Self::serve) does.
    pub fn routes(&self) -> axum::Router {
        http::routes(Arc::clone(&self.state))
    }

    /// Listen on the configured address until the process ends.
    pub async fn serve(self) -> std::io::Result<()> {
        let listener = tokio::net::TcpListener::bind(self.state.config.bind).await?;
        tracing::info!("CLASP Console on http://{}", listener.local_addr()?);
        self.serve_on(listener).await
    }

    /// Serve on a listener already bound.
    pub async fn serve_on(self, listener: tokio::net::TcpListener) -> std::io::Result<()> {
        history::spawn(Arc::downgrade(&self.state));
        let app = self.routes();
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    }
}
