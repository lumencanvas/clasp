//! `--console`: the web console beside the router.

use std::io::BufRead;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clasp_console::{Console, ConsoleConfig, Feature, HostInfo, Listener, Note, Setting};
use clasp_router::Router;

#[derive(clap::Args, Debug, Clone)]
pub struct ConsoleArgs {
    /// Serve the CLASP Console, a web UI for this router
    #[arg(long)]
    pub console: bool,

    /// Where the console listens. Keep it on loopback and reach it through
    /// an SSH tunnel or a TLS proxy
    #[arg(long, default_value = clasp_console::DEFAULT_BIND)]
    pub console_bind: SocketAddr,

    /// The console's own files: people, audit log, setup token
    /// [default: ~/.clasp/console]
    #[arg(long)]
    pub console_data: Option<PathBuf>,

    /// Make the first admin from the password in this file instead of a
    /// setup link
    #[arg(long)]
    pub console_admin_password_file: Option<PathBuf>,

    /// Name of the first admin
    #[arg(long, default_value = "admin")]
    pub console_admin_name: String,

    /// Allow a console bind beyond loopback over plain HTTP
    #[arg(long)]
    pub console_insecure: bool,

    /// Another host name the console answers to, such as the one a proxy
    /// forwards (repeatable)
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
}

impl ConsoleArgs {
    fn data_dir(&self) -> PathBuf {
        self.console_data.clone().unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".clasp")
                .join("console")
        })
    }
}

/// Handle `--console-reset-password`. Returns true when it ran.
pub fn reset_password(args: &ConsoleArgs) -> Result<bool> {
    let Some(name) = &args.console_reset_password else {
        return Ok(false);
    };
    eprintln!("New console password for {name} (one line, then Enter):");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let password = line.trim_end_matches(['\r', '\n']);
    clasp_console::reset_password(&args.data_dir(), name, password)
        .map_err(|e| anyhow::anyhow!(e))?;
    eprintln!("Done. {name} can sign in with the new password.");
    Ok(true)
}

/// What the router was started with, for the console's settings page.
pub struct HostFacts {
    pub transport: String,
    pub listen: SocketAddr,
    pub open: bool,
    pub tokens: usize,
    pub name: String,
    pub max_sessions: usize,
    pub journal: Option<String>,
    pub announce: bool,
}

fn host_info(facts: &HostFacts) -> HostInfo {
    let protected_by = if facts.open {
        "Nothing: anyone who can reach it".to_string()
    } else {
        format!("A token ({} configured)", facts.tokens)
    };
    let setting = |section: &str, label: &str, flag: &str, value: String, changed: bool| Setting {
        section: section.into(),
        label: label.into(),
        flag: flag.into(),
        value,
        changed,
    };
    let mut notes = Vec::new();
    if facts.open && !facts.listen.ip().is_loopback() {
        notes.push(Note::warn(
            "Anyone who can reach this router may read and write everything",
            "It runs with --auth-mode open on a network address. Use --auth-mode authenticated with tokens for anything beyond a closed network.",
        ));
    }
    let mut command = format!(
        "clasp-router --listen {} --transport {} --name {:?} --max-sessions {}",
        facts.listen, facts.transport, facts.name, facts.max_sessions
    );
    if !facts.open {
        command.push_str(" --auth-mode authenticated --token-file <tokens file>");
    }
    if let Some(journal) = &facts.journal {
        command.push_str(&format!(" --journal --journal-backend {journal}"));
    }
    if facts.announce {
        command.push_str(" --announce");
    }
    command.push_str(" --console");
    // Features this binary may have been built without.
    let optional = [
        ("quic", cfg!(feature = "quic")),
        ("tcp", cfg!(feature = "tcp")),
        ("journal", cfg!(feature = "journal")),
    ];
    let compiled = |name: &str| {
        optional
            .iter()
            .find(|(feature, _)| *feature == name)
            .is_none_or(|(_, built)| *built)
    };
    let feature = |name: &str, description: &str, enabled: bool, flag: Option<&str>| Feature {
        name: name.into(),
        description: description.into(),
        compiled: compiled(name),
        enabled,
        flag: flag.map(Into::into),
    };
    HostInfo {
        product: "clasp-router".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        listeners: vec![Listener {
            name: facts.transport.clone(),
            protocol: if facts.transport == "quic" {
                "udp"
            } else {
                "tcp"
            }
            .into(),
            address: facts.listen.to_string(),
            protected_by,
        }],
        features: vec![
            feature(
                "websocket",
                "WebSocket clients: browsers, apps, the CLI",
                facts.transport == "websocket",
                Some("--transport websocket"),
            ),
            feature(
                "quic",
                "QUIC clients: native apps over UDP",
                facts.transport == "quic",
                Some("--transport quic"),
            ),
            feature(
                "tcp",
                "Raw TCP clients: microcontrollers",
                facts.transport == "tcp",
                Some("--transport tcp"),
            ),
            feature(
                "journal",
                "Keep a journal of writes and replay it after a restart",
                facts.journal.is_some(),
                Some("--journal"),
            ),
            feature(
                "mdns",
                "Announce the router on the local network",
                facts.announce,
                Some("--announce"),
            ),
        ],
        settings: vec![
            setting(
                "Router",
                "Name clients see",
                "--name",
                facts.name.clone(),
                facts.name != "CLASP Router",
            ),
            setting(
                "Router",
                "Clients at once",
                "--max-sessions",
                facts.max_sessions.to_string(),
                facts.max_sessions != 100,
            ),
            setting(
                "Access",
                "Sign-in",
                "--auth-mode",
                if facts.open {
                    "open".into()
                } else {
                    "authenticated".into()
                },
                !facts.open,
            ),
            setting(
                "Access",
                "Tokens",
                "--token-file",
                if facts.open {
                    "none".into()
                } else {
                    "(hidden)".into()
                },
                !facts.open,
            ),
            setting(
                "Storage",
                "Journal",
                "--journal-backend",
                facts.journal.clone().unwrap_or_else(|| "off".into()),
                facts.journal.is_some(),
            ),
        ],
        command_line: Some(command),
        notes,
        capabilities: [
            (facts.transport.as_str(), true),
            ("auth", !facts.open),
            ("journal", facts.journal.is_some()),
            ("announce", facts.announce),
        ]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(key, _)| key.to_string())
        .collect(),
    }
}

/// Start the console in the background if `--console` was given.
pub fn start(args: &ConsoleArgs, router: &Router, facts: &HostFacts) -> Result<()> {
    if !args.console {
        return Ok(());
    }
    let config = ConsoleConfig {
        bind: args.console_bind,
        data_dir: args.data_dir(),
        admin_password_file: args.console_admin_password_file.clone(),
        admin_name: args.console_admin_name.clone(),
        insecure: args.console_insecure,
        allowed_hosts: args.console_allowed_hosts.clone(),
        secure_cookies: args.console_secure_cookies,
        trust_proxy: args.console_trust_proxy,
    };
    let console = Console::new(config, router.admin(), host_info(facts))
        .map_err(|e| anyhow::anyhow!(e))
        .context("the console could not start")?;
    if let Some(link) = console.setup_link() {
        tracing::warn!(
            "CLASP Console needs its first admin. Open this link within 30 minutes: {link} \
             (the token is also in {})",
            console.setup_token_path().display()
        );
    }
    tokio::spawn(async move {
        if let Err(error) = console.serve().await {
            tracing::error!("CLASP Console stopped: {error}");
        }
    });
    Ok(())
}
