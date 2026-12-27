//! What an OPC UA server bridge is given: where it listens, how clients
//! sign in, and which params it serves.

use serde::Deserialize;
use std::fmt;
use std::path::PathBuf;

/// The options an OPC UA server bridge reads.
pub const OPTIONS: &[&str] = &[
    "namespace",
    "namespace_uri",
    "endpoint_host",
    "security",
    "username",
    "password",
    "trust_clients",
    "pki_dir",
    "writes",
];

/// OPC UA's port.
pub const PORT: u16 = 4840;

/// What the endpoints ask of a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// One open endpoint: no signing, no encryption, anonymous.
    None,
    /// Basic256Sha256 and Aes256Sha256RsaPss, signed and encrypted.
    Encrypt,
}

/// A server, as configured.
#[derive(Clone, PartialEq)]
pub struct ServerSettings {
    /// Where it listens.
    pub host: String,
    pub port: u16,
    /// The host its endpoints say, which clients reach it by.
    pub endpoint_host: String,
    /// The params it serves.
    pub namespace: String,
    /// The OPC UA namespace its nodes are in.
    pub namespace_uri: String,
    pub security: Security,
    /// The one user a client signs in as; anonymous without it.
    pub user: Option<(String, String)>,
    /// Trust every client's certificate, rather than only those moved
    /// into `<pki_dir>/trusted/certs`.
    pub trust_clients: bool,
    pub pki_dir: PathBuf,
    /// Clients' writes reach the router.
    pub writes: bool,
}

impl fmt::Debug for ServerSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("endpoint_host", &self.endpoint_host)
            .field("namespace", &self.namespace)
            .field("namespace_uri", &self.namespace_uri)
            .field("security", &self.security)
            .field("user", &self.user.as_ref().map(|(name, _)| name))
            .field("trust_clients", &self.trust_clients)
            .field("pki_dir", &self.pki_dir)
            .field("writes", &self.writes)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    namespace: Option<String>,
    namespace_uri: Option<String>,
    endpoint_host: Option<String>,
    security: Option<String>,
    username: Option<String>,
    password: Option<String>,
    trust_clients: Option<bool>,
    pki_dir: Option<String>,
    writes: Option<bool>,
}

impl ServerSettings {
    /// The settings for server `name` listening at `addr`.
    pub fn from_options(
        name: &str,
        addr: &str,
        options: &serde_json::Value,
    ) -> Result<ServerSettings, String> {
        let options = match options {
            serde_json::Value::Null => serde_json::json!({}),
            other => other.clone(),
        };
        let o: Options = serde_json::from_value(options).map_err(|e| format!("options: {e}"))?;
        let (host, port) = listen(addr)?;
        let security = match o.security.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
            None => Security::None,
            Some(s) if s.is_empty() || s == "none" => Security::None,
            Some(s) if s == "encrypt" || s == "signandencrypt" => Security::Encrypt,
            Some(_) => return Err("security is none or encrypt".into()),
        };
        let user = match (o.username, o.password) {
            (None, None) => None,
            (Some(name), Some(password)) if !name.trim().is_empty() && !password.is_empty() => {
                Some((name.trim().to_string(), password))
            }
            (Some(_), _) => return Err("a username needs a password".into()),
            (None, Some(_)) => return Err("a password needs a username".into()),
        };
        if user.is_some() && security == Security::None {
            return Err(
                "a password would cross the network as it is: with a username, \
                        set security to encrypt"
                    .into(),
            );
        }
        let endpoint_host = match o.endpoint_host.map(|h| h.trim().to_string()) {
            Some(h) if !h.is_empty() => h,
            _ if unspecified(&host) => this_host(),
            _ => host.clone(),
        };
        let namespace_uri = match o.namespace_uri.map(|u| u.trim().to_string()) {
            // OPC UA's own namespace is its core nodes': nothing of ours
            // would be served there.
            Some(u) if u.trim_end_matches('/') == "http://opcfoundation.org/UA" => {
                return Err(
                    "namespace_uri is OPC UA's own: give one of yours, such as urn:plant".into(),
                )
            }
            Some(u) if !u.is_empty() => u,
            _ => "urn:clasp".to_string(),
        };
        Ok(ServerSettings {
            host,
            port,
            endpoint_host,
            namespace: match o.namespace.as_deref().map(str::trim) {
                None | Some("") => {
                    return Err("namespace is required: the params to serve, such as /plant".into())
                }
                given => crate::config::namespace(given, "")?,
            },
            namespace_uri,
            security,
            user,
            trust_clients: o.trust_clients.unwrap_or(false),
            // Its own: the certificate in it names this server.
            pki_dir: match o.pki_dir.map(|d| d.trim().to_string()) {
                Some(dir) if !dir.is_empty() => PathBuf::from(dir),
                _ => PathBuf::from("pki/opcua-server").join(name),
            },
            writes: o.writes.unwrap_or(false),
        })
    }

    /// The endpoint clients connect to.
    pub fn url(&self) -> String {
        let host = if self.endpoint_host.contains(':') {
            format!("[{}]", self.endpoint_host)
        } else {
            self.endpoint_host.clone()
        };
        format!("opc.tcp://{host}:{}/", self.port)
    }
}

/// The host and port in `addr`: `host:port`, `host`, `:port`, `[::]:port`
/// or an `opc.tcp://` URL.
fn listen(addr: &str) -> Result<(String, u16), String> {
    let addr = addr.trim();
    let addr = addr.strip_prefix("opc.tcp://").unwrap_or(addr);
    let addr = addr.trim_end_matches('/');
    let (host, port) = if let Some(rest) = addr.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or("an IPv6 address goes in brackets, as [::]:4840")?;
        (host, after.strip_prefix(':'))
    } else {
        match addr.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (addr, None),
        }
    };
    let port = match port {
        None => PORT,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("{p:?} is not a port"))?,
    };
    let host = if host.is_empty() { "0.0.0.0" } else { host };
    Ok((host.to_string(), port))
}

/// Whether `host` means every interface.
fn unspecified(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "[::]")
}

/// This computer's name, for endpoints of a server on every interface.
fn this_host() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
        .unwrap_or_else(|| "localhost".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(addr: &str, options: serde_json::Value) -> Result<ServerSettings, String> {
        ServerSettings::from_options("scada", addr, &options)
    }

    #[test]
    fn where_it_listens() {
        for (addr, host, port) in [
            ("127.0.0.1:4850", "127.0.0.1", 4850),
            ("127.0.0.1", "127.0.0.1", 4840),
            (":4841", "0.0.0.0", 4841),
            ("", "0.0.0.0", 4840),
            ("opc.tcp://plant-pc:4840/", "plant-pc", 4840),
            ("[::1]:4842", "::1", 4842),
        ] {
            let s = settings(addr, json!({"namespace": "/p"})).unwrap();
            assert_eq!((s.host.as_str(), s.port), (host, port), "{addr}");
        }
        assert!(settings("host:0", json!({"namespace": "/p"})).is_err());
        assert!(settings("host:port", json!({"namespace": "/p"})).is_err());
    }

    #[test]
    fn its_endpoint_names_the_host_clients_use() {
        let s = settings("127.0.0.1:4850", json!({"namespace": "/p"})).unwrap();
        assert_eq!(s.url(), "opc.tcp://127.0.0.1:4850/");
        let s = settings(
            ":4850",
            json!({"namespace": "/p", "endpoint_host": "scada-gw"}),
        )
        .unwrap();
        assert_eq!(s.url(), "opc.tcp://scada-gw:4850/");
        let s = settings("[::1]:4850", json!({"namespace": "/p"})).unwrap();
        assert_eq!(s.url(), "opc.tcp://[::1]:4850/");
        // On every interface, this computer's name.
        let s = settings(":4850", json!({"namespace": "/p"})).unwrap();
        assert_ne!(s.endpoint_host, "0.0.0.0");
    }

    #[test]
    fn defaults() {
        let e = settings("127.0.0.1", json!(null)).unwrap_err();
        assert!(e.contains("namespace is required"), "{e}");
        assert!(settings("127.0.0.1", json!({"namespace": "/"})).is_err());
        let s = settings("127.0.0.1", json!({"namespace": "plant/"})).unwrap();
        assert_eq!(s.namespace, "/plant");
        assert_eq!(s.namespace_uri, "urn:clasp");
        assert_eq!(s.security, Security::None);
        assert_eq!(s.user, None);
        assert!(!s.trust_clients && !s.writes);
        assert_eq!(s.pki_dir, PathBuf::from("pki/opcua-server/scada"));
        let e = settings(
            "127.0.0.1",
            json!({"namespace": "/p", "namespace_uri": "http://opcfoundation.org/UA/"}),
        )
        .unwrap_err();
        assert!(e.contains("OPC UA's own"), "{e}");
    }

    #[test]
    fn a_password_is_never_sent_in_the_open() {
        let e = settings(
            "127.0.0.1",
            json!({"namespace": "/p", "username": "scada", "password": "pw"}),
        )
        .unwrap_err();
        assert!(e.contains("security to encrypt"), "{e}");
        let s = settings(
            "127.0.0.1",
            json!({"namespace": "/p", "username": "scada", "password": "pw", "security": "encrypt"}),
        )
        .unwrap();
        assert_eq!(s.user, Some(("scada".into(), "pw".into())));
        assert!(!format!("{s:?}").contains("pw"));
        for bad in [
            json!({"namespace": "/p", "username": "scada", "security": "encrypt"}),
            json!({"namespace": "/p", "password": "pw", "security": "encrypt"}),
            json!({"namespace": "/p", "security": "sign"}),
            json!({"namespace": "/p", "port": 4840}),
        ] {
            assert!(settings("127.0.0.1", bad.clone()).is_err(), "{bad}");
        }
    }
}
