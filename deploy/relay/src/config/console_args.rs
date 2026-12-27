//! `--console` and its flags: the web console beside the relay. The flags
//! exist in every build so a command line reads the same everywhere; a
//! build without the `console` feature refuses `--console` at start.

use std::net::SocketAddr;
use std::path::PathBuf;

/// Where the console listens unless told otherwise.
pub const CONSOLE_DEFAULT_BIND: &str = "127.0.0.1:7380";

#[derive(clap::Args, Debug, Clone)]
pub struct ConsoleArgs {
    /// Serve the CLASP Console, a web UI for this relay: clients, the
    /// address space, a live signal tap, settings, people and an audit log
    #[arg(long)]
    pub console: bool,

    /// Where the console listens. Keep it on loopback and reach it through
    /// an SSH tunnel or a TLS proxy
    #[arg(long, default_value = CONSOLE_DEFAULT_BIND)]
    pub console_bind: SocketAddr,

    /// The console's own files: people, audit log, setup token
    #[arg(long, default_value = "relay-console")]
    pub console_data: PathBuf,

    /// Make the first admin from the password in this file instead of a
    /// one-time setup link
    #[arg(long)]
    pub console_admin_password_file: Option<PathBuf>,

    /// Name of the first admin
    #[arg(long, default_value = "admin")]
    pub console_admin_name: String,

    /// Allow a console bind beyond loopback over plain HTTP: passwords then
    /// cross the network in the clear
    #[arg(long)]
    pub console_insecure: bool,

    /// Another host name the console answers to, such as the one a TLS
    /// proxy forwards (repeatable)
    #[arg(long = "console-allowed-host")]
    pub console_allowed_hosts: Vec<String>,

    /// The console is behind a TLS proxy: mark its cookie Secure
    #[arg(long)]
    pub console_secure_cookies: bool,

    /// A reverse proxy on this machine fronts the console: take the client
    /// address from the last X-Forwarded-For entry of requests from
    /// loopback, for sign-in limits and the audit log
    #[arg(long)]
    pub console_trust_proxy: bool,

    /// Set a console password from a line on stdin, then exit. Creates the
    /// person as admin if needed
    #[arg(long, value_name = "NAME")]
    pub console_reset_password: Option<String>,

    /// Start on the command line alone, leaving out the settings set in
    /// the console (for when they keep the relay from starting)
    #[arg(long)]
    pub console_safe_mode: bool,
}

impl Default for ConsoleArgs {
    fn default() -> Self {
        Self {
            console: false,
            console_bind: CONSOLE_DEFAULT_BIND.parse().expect("valid default"),
            console_data: PathBuf::from("relay-console"),
            console_admin_password_file: None,
            console_admin_name: "admin".to_string(),
            console_insecure: false,
            console_allowed_hosts: Vec::new(),
            console_secure_cookies: false,
            console_trust_proxy: false,
            console_reset_password: None,
            console_safe_mode: false,
        }
    }
}
