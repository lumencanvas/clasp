//! OPC UA, as a client of a server's nodes, on async-opcua.
//!
//! The bridge's address is the server's endpoint, `opc.tcp://host:4840`
//! with its path if it has one (`opc.tcp://` and port 4840 are assumed
//! when left out). Each point's `source` is a node id (see [`source`]).
//! Points are read through one subscription per poll group, so the server
//! sends changes at the group's interval and nothing is polled. A point's
//! `type` is optional: the server says what its values are, and a write is
//! sent as the node's own data type.
//!
//! Options, beside the common ones:
//!
//! - `security_policy`: `None` (default), `Basic256Sha256`,
//!   `Aes128Sha256RsaOaep` or `Aes256Sha256RsaPss`;
//! - `security_mode`: `Sign` or `SignAndEncrypt` (the default with a
//!   policy), `None` without one;
//! - `username` and `password`, to sign in as a user rather than
//!   anonymously;
//! - `pki_dir`: where the gateway keeps its own certificate and the
//!   servers' (`pki/opcua` under the working directory unless given);
//! - `trust`: `first`, `listed` or `any` (see [`trust`]);
//! - `timeout_ms`: how long a request may take (5000).

mod browse;
mod driver;
mod endpoint;
#[cfg(feature = "opcua-server")]
pub mod server;
mod session;
pub mod source;
pub mod trust;
mod value;

use serde::Deserialize;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;
use ua::crypto::SecurityPolicy;
use ua::types::MessageSecurityMode;

pub use browse::browse;
pub use driver::OpcUaDriver;
pub use source::{parse as parse_source, OpcUaSources, Source};
pub use trust::Trust;

/// The options an OPC UA bridge reads.
pub const OPTIONS: &[&str] = &[
    "security_policy",
    "security_mode",
    "username",
    "password",
    "pki_dir",
    "trust",
    "timeout_ms",
];

/// The policies offered. The deprecated Basic128Rsa15 and Basic256 are
/// left out.
const POLICIES: &[SecurityPolicy] = &[
    SecurityPolicy::None,
    SecurityPolicy::Basic256Sha256,
    SecurityPolicy::Aes128Sha256RsaOaep,
    SecurityPolicy::Aes256Sha256RsaPss,
];

/// A policy's name as the options and messages write it, without the
/// dashes some tools put in (`Aes128-Sha256-RsaOaep`).
pub fn policy_name(policy: SecurityPolicy) -> String {
    policy.to_str().replace('-', "")
}

/// A server, as configured.
#[derive(Clone, PartialEq)]
pub struct Settings {
    /// The endpoint, `opc.tcp://host:port/path`.
    pub url: String,
    pub policy: SecurityPolicy,
    pub mode: MessageSecurityMode,
    /// A user name and password, or anonymous.
    pub user: Option<(String, String)>,
    pub pki_dir: PathBuf,
    pub trust: Trust,
    pub timeout: Duration,
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("url", &self.url)
            .field("policy", &self.policy)
            .field("mode", &self.mode)
            .field("user", &self.user.as_ref().map(|(name, _)| name))
            .field("pki_dir", &self.pki_dir)
            .field("trust", &self.trust)
            .field("timeout", &self.timeout)
            .finish()
    }
}

#[derive(Deserialize)]
struct Options {
    security_policy: Option<String>,
    security_mode: Option<String>,
    username: Option<String>,
    password: Option<String>,
    pki_dir: Option<String>,
    trust: Option<String>,
    timeout_ms: Option<u64>,
}

impl Settings {
    /// The settings for the server at `addr` from the bridge's options.
    pub fn from_options(addr: &str, options: &serde_json::Value) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let o: Options = serde_json::from_value(serde_json::Value::Object(mine))
            .map_err(|e| format!("options: {e}"))?;
        let url = endpoint::url(addr)?;
        let policy = match o.security_policy.as_deref().map(str::trim) {
            None | Some("") => SecurityPolicy::None,
            Some(name) => POLICIES
                .iter()
                .copied()
                .find(|p| {
                    policy_name(*p).eq_ignore_ascii_case(&name.replace('-', ""))
                        || p.to_uri() == name
                })
                .ok_or_else(|| {
                    format!(
                        "security_policy {name:?} is one of {}",
                        POLICIES
                            .iter()
                            .map(|p| policy_name(*p))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?,
        };
        let secured = policy != SecurityPolicy::None;
        let mode = match o
            .security_mode
            .as_deref()
            .map(|m| m.trim().to_ascii_lowercase().replace(['_', '-', ' '], ""))
            .as_deref()
        {
            None | Some("") if secured => MessageSecurityMode::SignAndEncrypt,
            None | Some("") | Some("none") => MessageSecurityMode::None,
            Some("sign") => MessageSecurityMode::Sign,
            Some("signandencrypt" | "encrypt") => MessageSecurityMode::SignAndEncrypt,
            Some(_) => {
                return Err("security_mode is None, Sign or SignAndEncrypt".into());
            }
        };
        if secured == (mode == MessageSecurityMode::None) {
            return Err(if secured {
                "a security policy needs security_mode Sign or SignAndEncrypt".into()
            } else {
                "security_mode Sign or SignAndEncrypt needs a security_policy".into()
            });
        }
        let user = match (o.username, o.password) {
            (None, None) => None,
            (Some(name), password) if !name.trim().is_empty() => {
                Some((name.trim().to_string(), password.unwrap_or_default()))
            }
            _ => return Err("a password needs a username".into()),
        };
        let trust = o.trust.as_deref().map_or(Ok(Trust::First), Trust::parse)?;
        let timeout = Duration::from_millis(o.timeout_ms.unwrap_or(5000));
        if !(Duration::from_millis(100)..=Duration::from_secs(120)).contains(&timeout) {
            return Err("timeout_ms is from 100 to 120000".into());
        }
        Ok(Settings {
            url,
            policy,
            mode,
            user,
            pki_dir: PathBuf::from(o.pki_dir.unwrap_or_else(|| "pki/opcua".into())),
            trust,
            timeout,
        })
    }

    /// Whether the gateway needs a certificate of its own: to sign or
    /// encrypt, or to send a password.
    pub fn needs_identity(&self) -> bool {
        self.policy != SecurityPolicy::None || self.user.is_some()
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod settings_tests;
