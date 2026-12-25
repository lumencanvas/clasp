//! CLASP Relay Server (Multi-Protocol)
//!
//! A CLASP relay server supporting multiple protocols:
//! - WebSocket (default, port 7330)
//! - QUIC (optional, port 7331)
//! - MQTT (optional, port 1883)
//! - OSC (optional, port 8000)
//!
//! All protocols share the same router state, allowing cross-protocol communication.
//!
//! # Usage
//!
//! ```bash
//! # Default (WebSocket only on port 7330)
//! clasp-relay
//!
//! # WebSocket + MQTT
//! clasp-relay --mqtt-port 1883
//!
//! # With auth enabled
//! clasp-relay --auth-port 7350
//!
//! # With app-specific rules
//! clasp-relay --auth-port 7350 --app-config config/chat.json
//!
//! # All protocols
//! clasp-relay --mqtt-port 1883 --osc-port 8000 --quic-port 7331 --cert cert.pem --key key.pem
//! ```

use anyhow::Result;
use clap::Parser;
use clasp_relay::config::{self, RelayConfig};
use clasp_relay::server;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> Result<()> {
    clasp_relay::crypto::install_crypto_provider();
    let cli = config::Cli::parse();

    // Setup logging (uses cli.verbose before conversion)
    let filter = if cli.verbose {
        EnvFilter::new("debug,clasp=trace")
    } else {
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
        clasp_relay::logging::quiet_dependencies(filter)
    };
    let filter_text = filter.to_string();

    let use_json = std::env::var("LOG_FORMAT")
        .map(|v| v.eq_ignore_ascii_case("json"))
        .unwrap_or(false);

    // Kept until exit: dropping it flushes the queued log lines.
    let (_log_guard, dropped_lines) = clasp_relay::logging::init(filter, use_json);
    clasp_relay::logging::report_dropped(dropped_lines);
    tracing::debug!("Log filter: {}", filter_text);

    #[cfg(feature = "console")]
    if clasp_relay::console::reset_password(&cli.console)? {
        return Ok(());
    }
    #[cfg(not(feature = "console"))]
    if cli.console.console_reset_password.is_some() {
        anyhow::bail!(
            "this relay was built without the console; rebuild with the `console` feature"
        );
    }

    // Convert CLI args to RelayConfig (loads --app-config if specified)
    let config = RelayConfig::try_from(cli).map_err(anyhow::Error::msg)?;

    // Rule-based validators are created in server.rs from the app config.
    // Library consumers can still inject compiled Rust validators via
    // RelayConfig.write_validator / .snapshot_filter (takes precedence).
    server::run(config).await
}
