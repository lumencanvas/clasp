//! The relay's side of the Diagnostics page: checks only it can run (do
//! its listeners answer, are its doors and console protected, when does
//! its certificate end, can it write its files, is its log keeping up),
//! its log level, its metrics and the warnings it logged lately.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clasp_console::diagnostics_host::folder_checks;
use clasp_console::{Answer, Check, CheckState, HostDiagnostics, Listener, LogLevel, LogLine};

use crate::config::RelayConfig;

/// How long a listener has to take a connection.
const ANSWER_WITHIN: Duration = Duration::from_secs(2);
/// A certificate ending sooner than this warns.
const CERT_WARN_DAYS: i64 = 21;

/// A file the relay writes, for the checks.
struct Written {
    id: &'static str,
    what: &'static str,
    folder: PathBuf,
    flag: &'static str,
}

pub(super) struct Relay {
    listeners: Vec<Listener>,
    /// Decided by the flags, so the same on every run.
    settled: Vec<Check>,
    cert: Option<PathBuf>,
    written: Vec<Written>,
}

impl Relay {
    pub(super) fn new(config: &RelayConfig) -> Self {
        Self {
            listeners: super::host::listeners(config)
                .into_iter()
                .filter(|l| l.protocol == "tcp" && l.name != "Console")
                .collect(),
            settled: settled(config),
            cert: config.cert.clone(),
            written: written(config),
        }
    }
}

impl HostDiagnostics for Relay {
    fn checks(&self) -> Answer<Vec<Check>> {
        let listeners = self.listeners.clone();
        let settled = self.settled.clone();
        let cert = self.cert.clone();
        let written: Vec<_> = self
            .written
            .iter()
            .map(|w| (w.id, w.what, w.folder.clone(), w.flag))
            .collect();
        Box::pin(async move {
            let mut checks = answers(listeners).await;
            checks.extend(settled);
            let files = tokio::task::spawn_blocking(move || {
                let mut checks = vec![certificate(cert.as_deref())];
                for (id, what, folder, flag) in by_folder(written) {
                    checks.extend(folder_checks(id, &what, &folder, flag));
                }
                checks.push(log_check());
                checks
            })
            .await
            .map_err(|e| e.to_string())?;
            checks.extend(files);
            Ok(checks)
        })
    }

    fn log_level(&self) -> Option<LogLevel> {
        let (current, started) = crate::log_control::filters()?;
        Some(LogLevel { current, started })
    }

    fn set_log_level(&self, filter: &str) -> Result<LogLevel, String> {
        let before = crate::log_control::filters().map(|(current, _)| current);
        let (current, started) = crate::log_control::set(filter)?;
        // At warn, so the line is kept under any level but error: someone
        // reading the log later sees why lines stop or start.
        tracing::warn!(
            "Log filter changed from the console to {current} (was {}); the relay starts with {started} again",
            before.as_deref().unwrap_or("unknown")
        );
        Ok(LogLevel { current, started })
    }

    fn metrics(&self) -> Option<String> {
        #[cfg(feature = "metrics")]
        return crate::metrics_export::handle().map(|h| h.render());
        #[cfg(not(feature = "metrics"))]
        None
    }

    fn warnings(&self) -> Option<Vec<LogLine>> {
        crate::log_control::filters()?;
        Some(
            crate::log_control::recent()
                .into_iter()
                .map(|l| LogLine {
                    at: l.at,
                    level: l.level.to_string(),
                    target: l.target,
                    message: l.message,
                })
                .collect(),
        )
    }
}

/// Where to connect to reach a listener bound to `address`: an
/// unspecified address is reached on loopback.
fn reach(address: &str) -> Option<SocketAddr> {
    let mut addr: SocketAddr = address.parse().ok()?;
    match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => addr.set_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        IpAddr::V6(ip) if ip.is_unspecified() => addr.set_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        _ => {}
    }
    Some(addr)
}

/// Does each TCP listener take a connection.
async fn answers(listeners: Vec<Listener>) -> Vec<Check> {
    let mut tries = tokio::task::JoinSet::new();
    for (order, listener) in listeners.into_iter().enumerate() {
        tries.spawn(async move {
            let id = format!("listener-{}", slug(&listener.name));
            let title = format!("{} answers on {}", listener.name, listener.address);
            let check = match reach(&listener.address) {
                None => Check::new(id, "Ways in", title, CheckState::Warn, format!("{} is not an address the relay can dial.", listener.address)),
                Some(addr) => match tokio::time::timeout(ANSWER_WITHIN, tokio::net::TcpStream::connect(addr)).await {
                    Ok(Ok(_)) => Check::new(id, "Ways in", title, CheckState::Ok, format!("It took a connection on {addr}.")),
                    Ok(Err(e)) => Check::new(id, "Ways in", title, CheckState::Bad, format!("Connecting to {addr} failed: {e}."))
                        .fix("The relay may have lost the port, or a firewall on this machine blocks it. Its log says what happened at start."),
                    Err(_) => Check::new(id, "Ways in", title, CheckState::Bad, format!("No answer from {addr} within {} s.", ANSWER_WITHIN.as_secs()))
                        .fix("The relay is overloaded or something holds the connection. Look at CPU and the log."),
                },
            };
            (order, check)
        });
    }
    let mut checks = Vec::new();
    while let Some(done) = tries.join_next().await {
        if let Ok(check) = done {
            checks.push(check);
        }
    }
    checks.sort_by_key(|(order, _)| *order);
    checks.into_iter().map(|(_, c)| c).collect()
}

fn slug(name: &str) -> String {
    name.chars()
        .filter_map(|c| match c {
            'a'..='z' | '0'..='9' => Some(c),
            'A'..='Z' => Some(c.to_ascii_lowercase()),
            ' ' => Some('-'),
            _ => None,
        })
        .collect()
}

/// The checks the flags decide: sign-in, open doors, the console.
fn settled(c: &RelayConfig) -> Vec<Check> {
    let mut checks = Vec::new();
    let loopback = matches!(c.host.as_str(), "127.0.0.1" | "localhost" | "::1");
    let signed = c.auth_port.is_some();
    checks.push(if signed {
        Check::new("sign-in-on", "Security", "Clients need a token", CheckState::Ok, "Sign-in is on: every client presents a token, held to its scopes.")
    } else if loopback {
        Check::new("sign-in-on", "Security", "Clients need a token", CheckState::Ok, "Sign-in is off, and the relay listens on this machine only.")
    } else {
        Check::new("sign-in-on", "Security", "Clients need a token", CheckState::Warn, format!("Sign-in is off and the relay listens on {}: anyone who can reach it may read and write everything.", c.host))
            .fix("Fine on a closed network or a public playground. Otherwise turn on sign-in with --auth-port, or listen on 127.0.0.1 with --host.")
    }
    .flag("--auth-port"));
    if signed && c.mqtt_port.is_some() && c.listen.allow_anonymous_mqtt {
        checks.push(
            Check::new("mqtt-anonymous", "Security", "MQTT clients need a token", CheckState::Warn, "--allow-anonymous-mqtt lets MQTT clients connect without one, with the scopes in --mqtt-anonymous-scopes.")
                .fix("Keep those scopes as narrow as the devices need.")
                .flag("--allow-anonymous-mqtt"),
        );
    }
    if signed && c.osc_port.is_some() && c.listen.allow_unauthenticated_osc {
        checks.push(
            Check::new(
                "osc-open",
                "Security",
                "OSC writes need a token",
                CheckState::Warn,
                "OSC carries no token, and --allow-unauthenticated-osc takes its messages anyway.",
            )
            .fix("Keep the OSC port on a closed network, or bind the relay to it there.")
            .flag("--allow-unauthenticated-osc"),
        );
    }
    let bind = c.console.console_bind;
    checks.push(if bind.ip().is_loopback() {
        Check::new("console-exposure", "Security", "The console is not open to the network", CheckState::Ok, format!("It listens on {bind}, so only this machine reaches it."))
    } else if c.console.console_insecure {
        Check::new("console-exposure", "Security", "The console is not open to the network", CheckState::Bad, format!("It listens on {bind} over plain HTTP: passwords and sign-in cookies can be read on the network."))
            .fix("Put it behind a TLS proxy with --console-secure-cookies, or listen on 127.0.0.1 and reach it over an SSH tunnel.")
    } else {
        Check::new("console-exposure", "Security", "The console is not open to the network", CheckState::Ok, format!("It listens on {bind} behind a proxy that serves it over TLS."))
    }
    .flag("--console-bind"));
    checks
}

/// When the certificate ends.
fn certificate(cert: Option<&Path>) -> Check {
    let title = "The certificate is valid";
    let Some(path) = cert else {
        return Check::new(
            "certificate",
            "Certificate",
            title,
            CheckState::Off,
            "No --cert: the relay serves no TLS itself.",
        )
        .flag("--cert");
    };
    #[cfg(any(feature = "websocket", feature = "quic"))]
    let ends = super::certificate::not_after(path);
    #[cfg(not(any(feature = "websocket", feature = "quic")))]
    let ends: Result<i64, String> = Err("this build reads no certificates".into());
    let shown = path.display();
    match ends {
        Err(reason) => Check::new("certificate", "Certificate", title, CheckState::Bad, format!("{shown}: {reason}."))
            .fix("Check the path and that the relay may read the file."),
        Ok(end) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            #[cfg(any(feature = "websocket", feature = "quic"))]
            let on = super::certificate::date(end);
            #[cfg(not(any(feature = "websocket", feature = "quic")))]
            let on = end.to_string();
            let days = (end - now).div_euclid(86_400);
            let renew = "Renew it and replace the file. WebSocket over TLS takes the new one by itself; QUIC and MQTT take it at the next restart.";
            if end <= now {
                Check::new("certificate", "Certificate", title, CheckState::Bad, format!("It ended on {on}: clients refuse the connection.")).fix(renew)
            } else if days < CERT_WARN_DAYS {
                Check::new("certificate", "Certificate", title, CheckState::Warn, format!("It ends in {days} days, on {on}.")).fix(renew)
            } else {
                Check::new("certificate", "Certificate", title, CheckState::Ok, format!("Good until {on}, {days} days from now."))
            }
        }
    }
    .flag("--cert")
}

/// One entry per folder, naming everything the relay keeps there, so
/// four files in one folder make one check and not four. The id and flag
/// are the first file's.
fn by_folder(
    written: Vec<(&'static str, &'static str, PathBuf, &'static str)>,
) -> Vec<(&'static str, String, PathBuf, &'static str)> {
    let mut out: Vec<(&'static str, Vec<&'static str>, PathBuf, &'static str)> = Vec::new();
    for (id, what, folder, flag) in written {
        let same = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        let found = out
            .iter_mut()
            .find(|(_, _, f, _)| std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()) == same);
        match found {
            Some((_, whats, _, _)) => whats.push(what),
            None => out.push((id, vec![what], folder, flag)),
        }
    }
    out.into_iter()
        .map(|(id, whats, folder, flag)| (id, names(&whats), folder, flag))
        .collect()
}

/// "The journal", "The journal and the rules file", "A, b and c".
fn names(whats: &[&str]) -> String {
    let lower = |w: &str| {
        let mut chars = w.chars();
        match chars.next() {
            Some(first) => first.to_lowercase().chain(chars).collect::<String>(),
            None => String::new(),
        }
    };
    match whats {
        [] => String::new(),
        [one] => one.to_string(),
        [first, middle @ .., last] => {
            let mut out = first.to_string();
            for w in middle {
                out.push_str(", ");
                out.push_str(&lower(w));
            }
            out.push_str(" and ");
            out.push_str(&lower(last));
            out
        }
    }
}

/// The folders the relay writes files into.
fn written(c: &RelayConfig) -> Vec<Written> {
    let folder = |file: &Path| match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut out = Vec::new();
    if let Some(path) = &c.persist {
        out.push(Written {
            id: "persist",
            what: "The snapshot of values",
            folder: folder(path),
            flag: "--persist",
        });
    }
    if let Some(path) = c.journal.as_ref().filter(|_| c.journal_backend != "defra") {
        out.push(Written {
            id: "journal",
            what: "The journal",
            folder: folder(path),
            flag: "--journal",
        });
    }
    if let Some(path) = &c.rules {
        out.push(Written {
            id: "rules",
            what: "The rules file",
            folder: folder(path),
            flag: "--rules",
        });
    }
    if let Some(path) = &c.registry_db {
        out.push(Written {
            id: "registry",
            what: "The entity registry",
            folder: folder(path),
            flag: "--registry-db",
        });
    }
    // Without --bridges the file is in the console's data folder, which the
    // console checks itself.
    if let Some(path) = &c.bridges {
        out.push(Written {
            id: "bridges",
            what: "The bridges file",
            folder: folder(path),
            flag: "--bridges",
        });
    }
    out
}

/// Is the log keeping up.
fn log_check() -> Check {
    let title = "The log keeps up";
    match crate::log_control::dropped_lines() {
        None => Check::new("log", "Logs", title, CheckState::Off, "The program the relay runs in writes its log."),
        Some(0) => Check::new("log", "Logs", title, CheckState::Ok, "No log lines were dropped."),
        Some(n) => Check::new("log", "Logs", title, CheckState::Warn, format!("{n} log lines were dropped: whatever reads the relay's output is slower than it logs."))
            .fix("Send the output to something faster, or log less: lower the log level below."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unspecified_addresses_are_reached_on_loopback() {
        assert_eq!(
            reach("0.0.0.0:7330"),
            Some("127.0.0.1:7330".parse().unwrap())
        );
        assert_eq!(reach("[::]:7330"), Some("[::1]:7330".parse().unwrap()));
        assert_eq!(
            reach("10.0.0.2:1883"),
            Some("10.0.0.2:1883".parse().unwrap())
        );
        assert_eq!(reach("localhost:7330"), None);
    }

    #[tokio::test]
    async fn a_bound_port_answers_and_a_closed_one_does_not() {
        let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let listener = |name: &str, address: String| Listener {
            name: name.into(),
            protocol: "tcp".into(),
            address,
            protected_by: String::new(),
        };
        let checks = answers(vec![
            listener("WebSocket", open.local_addr().unwrap().to_string()),
            listener("Token API", closed_addr.to_string()),
        ])
        .await;
        assert_eq!(checks[0].id, "listener-websocket");
        assert_eq!(checks[0].state, CheckState::Ok);
        assert_eq!(checks[1].id, "listener-token-api");
        assert_eq!(checks[1].state, CheckState::Bad);
        assert!(checks[1].fix.is_some());
    }

    #[test]
    fn an_open_relay_on_the_network_warns_and_a_plain_console_fails() {
        let mut config = RelayConfig {
            host: "0.0.0.0".into(),
            ..Default::default()
        };
        config.console.console_bind = "0.0.0.0:7380".parse().unwrap();
        config.console.console_insecure = true;
        let checks = settled(&config);
        let state = |id: &str| checks.iter().find(|c| c.id == id).unwrap().state;
        assert_eq!(state("sign-in-on"), CheckState::Warn);
        assert_eq!(state("console-exposure"), CheckState::Bad);
        let local = RelayConfig {
            host: "127.0.0.1".into(),
            ..Default::default()
        };
        let checks = settled(&local);
        assert!(
            checks.iter().all(|c| c.state == CheckState::Ok),
            "{checks:?}"
        );
    }

    #[test]
    fn no_certificate_is_off() {
        assert_eq!(certificate(None).state, CheckState::Off);
    }

    #[test]
    fn files_in_one_folder_make_one_check() {
        let here = PathBuf::from(".");
        let other = std::env::temp_dir();
        let grouped = by_folder(vec![
            (
                "persist",
                "The snapshot of values",
                here.clone(),
                "--persist",
            ),
            ("rules", "The rules file", other.clone(), "--rules"),
            ("journal", "The journal", here.clone(), "--journal"),
            (
                "registry",
                "The entity registry",
                PathBuf::from("./"),
                "--registry-db",
            ),
        ]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].0, "persist");
        assert_eq!(
            grouped[0].1,
            "The snapshot of values, the journal and the entity registry"
        );
        assert_eq!(grouped[1].1, "The rules file");
        assert_eq!(
            names(&["The journal", "The rules file"]),
            "The journal and the rules file"
        );
    }
}
