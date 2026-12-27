//! The CLASP Console beside the relay, when `--console` is given.

mod app;
mod capabilities;
#[cfg(any(feature = "websocket", feature = "quic"))]
mod certificate;
mod diagnostics;
#[cfg(feature = "federation")]
mod federation;
#[cfg(feature = "journal")]
mod history;
mod host;
#[cfg(feature = "lens")]
mod lenses;
mod settings;

use std::io::BufRead;
use std::sync::Arc;

use anyhow::{Context, Result};
use clasp_console::{Console, ConsoleConfig};
use clasp_router::Router;

use crate::config::{ConsoleArgs, RelayConfig};

pub(crate) use host::listeners;
pub(crate) use settings::labels as setting_labels;

/// Handle `--console-reset-password`: read a line from stdin and set it as
/// the person's password. Returns true when it ran, and the relay should
/// exit.
pub fn reset_password(args: &ConsoleArgs) -> Result<bool> {
    let Some(name) = &args.console_reset_password else {
        return Ok(false);
    };
    eprintln!("New console password for {name} (one line, then Enter):");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let password = line.trim_end_matches(['\r', '\n']);
    clasp_console::reset_password(&args.console_data, name, password)
        .map_err(|e| anyhow::anyhow!(e))?;
    eprintln!("Done. {name} can sign in with the new password.");
    Ok(true)
}

/// The store of keys the console makes, when the console is on and the
/// relay checks tokens (`--auth-port`). The relay's validator chain and the
/// console share it.
pub fn keys(config: &RelayConfig) -> Result<Option<Arc<clasp_console::Keys>>> {
    if !config.console.console || config.auth_port.is_none() {
        return Ok(None);
    }
    let keys = clasp_console::Keys::open(&config.console.console_data)
        .map_err(|e| anyhow::anyhow!(e))
        .context("the console's keys could not be read")?;
    Ok(Some(Arc::new(keys)))
}

/// Start the console in the background if `--console` was given.
pub fn start(
    config: &RelayConfig,
    router: &Router,
    protocols: &[&str],
    keys: Option<Arc<clasp_console::Keys>>,
    #[cfg(feature = "bridges")] bridges: Option<Arc<crate::bridges::Hosting>>,
    #[cfg(feature = "journal")] journal: Option<Arc<dyn clasp_journal::Journal>>,
    #[cfg(feature = "federation")] federation_link: Option<
        Arc<crate::federation_status::LinkStatus>,
    >,
) -> Result<()> {
    let args = &config.console;
    if !args.console {
        return Ok(());
    }
    let console_config = ConsoleConfig {
        bind: args.console_bind,
        data_dir: args.console_data.clone(),
        admin_password_file: args.console_admin_password_file.clone(),
        admin_name: args.console_admin_name.clone(),
        insecure: args.console_insecure,
        allowed_hosts: args.console_allowed_hosts.clone(),
        secure_cookies: args.console_secure_cookies,
        trust_proxy: args.console_trust_proxy,
    };
    let console = Console::new(
        console_config,
        router.admin(),
        host::describe(config, protocols),
    )
    .map_err(|e| anyhow::anyhow!(e))
    .context("the console could not start")?;
    if let Some(keys) = keys {
        console.use_keys(keys);
    }
    // Rule changes made in the console are written back to --rules.
    if let Some(path) = &config.rules {
        console.use_rules_file(path.clone());
    }
    console.use_diagnostics(Arc::new(diagnostics::Relay::new(config)));
    console.use_app_config(Arc::new(app::AppRules::new(
        config.app_config_path.clone(),
        config.app_config.clone(),
        router.admin(),
    )));
    #[cfg(feature = "lens")]
    console.use_lenses(lenses::lenses(config));
    #[cfg(feature = "bridges")]
    if let Some(bridges) = bridges {
        console.use_bridges(Arc::new(crate::bridges::page::Page(bridges)));
    }
    #[cfg(feature = "journal")]
    if let Some(journal) = journal {
        console.use_history(Arc::new(history::Record::new(journal, config)));
    }
    #[cfg(feature = "federation")]
    if let Some(link) = federation_link {
        console.use_federation(Arc::new(federation::Link(link)));
    }
    // The binary's settings, changed from the console and applied by a
    // restart. A relay embedded as a library shows its settings only.
    if let Some(host) = crate::managed::host::host() {
        console.use_config(host);
        let carrying = console.clone();
        crate::managed::restart::before_restart(move || carrying.carry_sign_ins());
    }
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
