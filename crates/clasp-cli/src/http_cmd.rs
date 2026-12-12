//! `clasp http`: a REST API over CLASP signals, served by the HTTP bridge.

use anyhow::Result;
use colored::Colorize;
use tokio::sync::mpsc;

/// Who may call `clasp http`.
pub struct HttpAccess {
    pub token: Option<String>,
    pub cors_origins: Vec<String>,
    pub allow_unauthenticated: bool,
}

pub async fn run_http_server(
    bind: &str,
    base_path: &str,
    access: HttpAccess,
    shutdown_rx: &mut mpsc::Receiver<()>,
) -> Result<()> {
    use clasp_bridge::{Bridge, HttpBridge, HttpBridgeConfig, HttpMode};

    let config = HttpBridgeConfig {
        mode: HttpMode::Server,
        url: bind.to_string(),
        base_path: base_path.to_string(),
        auth_token: access.token,
        cors_origins: access.cors_origins,
        allow_unauthenticated: access.allow_unauthenticated,
        ..Default::default()
    };

    let mut bridge = HttpBridge::new(config);
    let mut event_rx = bridge.start().await?;

    println!("{} HTTP server started", "OK".green().bold());
    println!("  Endpoints:");
    println!("    GET  {}/signals       - List all signals", base_path);
    println!("    GET  {}/*path         - Get signal value", base_path);
    println!("    PUT  {}/*path         - Set signal value", base_path);
    println!("    POST {}/*path         - Publish event", base_path);
    println!("    GET  {}/health        - Health check", base_path);

    loop {
        tokio::select! {
            event = event_rx.recv() => {
                if let Some(event) = event {
                    println!("{} {:?}", "HTTP".cyan(), event);
                }
            }
            _ = shutdown_rx.recv() => {
                bridge.stop().await?;
                break;
            }
        }
    }

    Ok(())
}
