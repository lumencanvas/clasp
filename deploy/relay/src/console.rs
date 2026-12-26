//! The CLASP Console beside the relay, when `--console` is given.

mod host;
mod settings;

use std::io::BufRead;

use anyhow::{Context, Result};
use clasp_console::{Console, ConsoleConfig};
use clasp_router::Router;

use crate::config::{ConsoleArgs, RelayConfig};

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

/// Start the console in the background if `--console` was given.
pub fn start(config: &RelayConfig, router: &Router, protocols: &[&str]) -> Result<()> {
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
