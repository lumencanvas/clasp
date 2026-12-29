//! CLASP Relay: embeddable multi-protocol relay server.
//!
//! # Library usage
//!
//! ```rust,no_run
//! use clasp_relay::config::RelayConfig;
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     let config = RelayConfig {
//!         ws_port: 7330,
//!         auth_port: Some(7350),
//!         ..Default::default()
//!     };
//!     clasp_relay::server::run(config).await
//! }
//! ```
//!
//! # With app config (programmatic)
//!
//! ```rust,no_run
//! use clasp_relay::config::RelayConfig;
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     let json = std::fs::read_to_string("config/chat.json").unwrap();
//!     let app_config: clasp_relay::app_config::AppConfig = serde_json::from_str(&json).unwrap();
//!     let config = RelayConfig {
//!         ws_port: 7330,
//!         auth_port: Some(7350),
//!         app_config: Some(app_config),
//!         ..Default::default()
//!     };
//!     clasp_relay::server::run(config).await
//! }
//! ```

#[cfg(feature = "announce")]
pub mod announce;
pub mod app_config;
pub mod auth;
pub mod bridges;
pub mod config;
#[cfg(feature = "console")]
pub mod console;
pub mod cpsk;
pub mod crypto;
#[cfg(feature = "federation")]
pub mod federation;
#[cfg(feature = "federation")]
pub mod federation_status;
pub mod health;
pub mod http_serve;
#[cfg(feature = "metrics")]
pub mod metrics_export;
#[cfg(feature = "lens")]
pub mod lens;
#[cfg(feature = "journal")]
pub mod journal_api;
#[cfg(feature = "journal")]
pub mod journal_retention;
pub mod log_control;
pub mod logging;
#[cfg(feature = "console")]
pub mod managed;
#[cfg(feature = "nats")]
pub mod nats_connect;
#[cfg(feature = "nats")]
pub mod param_kv;
#[cfg(feature = "registry")]
pub mod registry;
#[cfg(feature = "rendezvous")]
pub mod rendezvous;
pub mod server;
#[cfg(feature = "caps")]
pub mod signed_token;
