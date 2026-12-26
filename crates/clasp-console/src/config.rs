//! Where the console listens and keeps its files.

use std::net::SocketAddr;
use std::path::PathBuf;

/// The console's default address: this machine only.
pub const DEFAULT_BIND: &str = "127.0.0.1:7380";

/// How the console runs.
#[derive(Clone, Debug)]
pub struct ConsoleConfig {
    /// Where it listens. Loopback unless [`insecure`](Self::insecure).
    pub bind: SocketAddr,
    /// Where it keeps its people, audit log and setup token. Created with
    /// owner-only permissions.
    pub data_dir: PathBuf,
    /// A file holding the first admin's password, for installs with no one
    /// at a browser. Read once, when no admin exists yet.
    pub admin_password_file: Option<PathBuf>,
    /// Name of the first admin. Changeable at setup.
    pub admin_name: String,
    /// Listen beyond this machine over plain HTTP. Passwords and session
    /// cookies then cross the network in the clear: only for a closed
    /// network, or behind a TLS proxy.
    pub insecure: bool,
    /// Host names the console answers to besides `localhost` and the
    /// loopback addresses, such as the name a proxy forwards. Requests for
    /// any other host are refused, which stops DNS rebinding.
    pub allowed_hosts: Vec<String>,
    /// The cookie is marked Secure. Set when a TLS proxy fronts the console.
    pub secure_cookies: bool,
    /// A reverse proxy on this machine fronts the console. A request that
    /// arrives from loopback then counts as coming from the last address
    /// in its `X-Forwarded-For` header, the one the proxy saw, so sign-in
    /// limits and the audit log tell people apart. Leave it off otherwise:
    /// a client could then pick its own address.
    pub trust_proxy: bool,
}

impl ConsoleConfig {
    /// A console on [`DEFAULT_BIND`] keeping its files in `data_dir`.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            bind: DEFAULT_BIND.parse().expect("valid default"),
            data_dir: data_dir.into(),
            admin_password_file: None,
            admin_name: "admin".to_string(),
            insecure: false,
            allowed_hosts: Vec::new(),
            secure_cookies: false,
            trust_proxy: false,
        }
    }

    /// Why this configuration may not run, if it may not.
    pub fn check(&self) -> Result<(), String> {
        if !self.bind.ip().is_loopback() && !self.insecure {
            return Err(format!(
                "the console would listen on {}, beyond this machine, over plain HTTP. \
                 Keep it on 127.0.0.1 and reach it through an SSH tunnel or a TLS proxy, \
                 or pass --console-insecure on a closed network",
                self.bind
            ));
        }
        if self.admin_name.trim().is_empty() {
            return Err("the first admin needs a name".to_string());
        }
        Ok(())
    }

    /// Whether a request naming `host` (the Host header, port included)
    /// is one the console answers.
    pub fn host_allowed(&self, host: &str) -> bool {
        let name = host_name(host);
        matches!(name, "localhost" | "127.0.0.1" | "::1")
            || name == self.bind.ip().to_string()
            || self.allowed_hosts.iter().any(|allowed| allowed == name)
    }
}

/// The host part of a Host header: no port, no brackets.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_public_bind_without_insecure() {
        let mut config = ConsoleConfig::new("/tmp/x");
        assert!(config.check().is_ok());
        config.bind = "0.0.0.0:7380".parse().unwrap();
        assert!(config.check().is_err());
        config.insecure = true;
        assert!(config.check().is_ok());
    }

    #[test]
    fn answers_loopback_names_and_allowed_hosts_only() {
        let mut config = ConsoleConfig::new("/tmp/x");
        for host in [
            "localhost:7380",
            "127.0.0.1:7380",
            "[::1]:7380",
            "localhost",
        ] {
            assert!(config.host_allowed(host), "{host}");
        }
        assert!(!config.host_allowed("evil.example:7380"));
        config.allowed_hosts.push("console.stage.lan".into());
        assert!(config.host_allowed("console.stage.lan"));
        config.bind = "10.0.0.5:7380".parse().unwrap();
        assert!(config.host_allowed("10.0.0.5:7380"));
    }
}
