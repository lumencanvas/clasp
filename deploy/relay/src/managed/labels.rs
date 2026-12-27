//! A section and a short name for each flag the console's settings table
//! does not list, so every setting on the Settings page has a place and a
//! name rather than a sentence of help.

/// (flag, section, name), by section.
const MORE: &[(&str, &str, &str)] = &[
    ("--verbose", "Server", "Verbose logging"),
    ("--announce", "Server", "Announce on the local network"),
    ("--rate-limit", "Server", "Messages per second per client"),
    ("--rate-burst", "Server", "Burst above that rate"),
    (
        "--app-config",
        "Access",
        "App config: scopes and write rules",
    ),
    ("--auth-db", "Access", "Sign-in database"),
    (
        "--trusted-proxy",
        "Access",
        "Proxy in front of the token API",
    ),
    ("--token-audience", "Access", "Token audience"),
    (
        "--token-verify-key",
        "Access",
        "Other keys whose tokens count",
    ),
    ("--entity-token-max-age", "Access", "Oldest entity token, s"),
    ("--trust-anchor", "Access", "Capability token trust anchor"),
    ("--cap-max-depth", "Access", "Capability delegation depth"),
    ("--admin-port", "Access", "Admin API port"),
    ("--admin-host", "Access", "Admin API address"),
    ("--cert", "Protocols", "TLS certificate"),
    ("--key", "Protocols", "TLS private key"),
    (
        "--allow-plaintext-mqtt",
        "Protocols",
        "MQTT without TLS, no warning",
    ),
    (
        "--mqtt-anonymous-scopes",
        "Protocols",
        "Scopes of anonymous MQTT clients",
    ),
    ("--rendezvous-port", "Protocols", "Rendezvous port"),
    (
        "--rendezvous-ttl",
        "Protocols",
        "Rendezvous registration lifetime, s",
    ),
    ("--max-params", "State", "Values held, at most"),
    ("--max-state-bytes", "State", "Value memory, at most"),
    ("--welcome-snapshot", "State", "Values sent on connect"),
    ("--registry-db", "State", "Entity registry database"),
    ("--journal-backend", "State", "Journal store"),
    ("--journal-max-entries", "State", "Journal entries kept"),
    ("--defra-url", "State", "DefraDB address"),
    ("--lenses", "State", "Lens file"),
    ("--replay-pattern", "State", "Events kept for replay"),
    ("--replay-max-age", "State", "Oldest event replayed, s"),
    ("--replay-max-bytes", "State", "Replay log size"),
    ("--nats-user", "Cluster", "NATS user"),
    ("--nats-creds", "Cluster", "NATS credentials file"),
    ("--nats-tls-ca", "Cluster", "NATS CA certificate"),
    ("--nats-require-tls", "Cluster", "NATS only over TLS"),
    (
        "--nats-max-event-age",
        "Cluster",
        "Events held while NATS is away, s",
    ),
    ("--max-bus-subjects", "Cluster", "NATS subjects, at most"),
    (
        "--no-bus-state-sync",
        "Cluster",
        "No values from other pods on start",
    ),
    ("--kv-replicas", "Cluster", "Value bucket replicas"),
    (
        "--param-cache-keep",
        "Cluster",
        "Unwatched values kept in memory, s",
    ),
    ("--strict-params", "Cluster", "Strict addresses"),
    ("--strict-lock-lease", "Cluster", "Strict lock lease, s"),
    ("--replay-stream", "Cluster", "Replay stream"),
    ("--replay-replicas", "Cluster", "Replay stream replicas"),
    ("--presence-heartbeat", "Cluster", "Presence heartbeat, s"),
    ("--presence-ttl", "Cluster", "Presence lifetime, s"),
    (
        "--federation-namespace",
        "Federation",
        "Namespaces this relay owns",
    ),
    ("--health-host", "Observability", "Health address"),
    ("--metrics-host", "Observability", "Metrics address"),
    ("--console", "Console", "Console on"),
    ("--console-bind", "Console", "Console address"),
    (
        "--console-allowed-host",
        "Console",
        "Other host names for the console",
    ),
    (
        "--console-insecure",
        "Console",
        "Plain HTTP beyond loopback",
    ),
    (
        "--console-secure-cookies",
        "Console",
        "Secure cookie, behind a TLS proxy",
    ),
    (
        "--console-trust-proxy",
        "Console",
        "Client address from a local proxy",
    ),
    ("--console-admin-name", "Console", "First admin's name"),
    (
        "--console-admin-password-file",
        "Console",
        "First admin's password file",
    ),
    ("--console-data", "Console", "Console data folder"),
    (
        "--console-reset-password",
        "Console",
        "Reset a password and exit",
    ),
    ("--console-safe-mode", "Console", "Safe mode"),
];

/// The section and name of `flag`, if this table has them.
pub(super) fn find(flag: &str) -> Option<(&'static str, &'static str)> {
    MORE.iter()
        .find(|(f, _, _)| *f == flag)
        .map(|(_, section, name)| (*section, *name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    /// A flag added to the relay needs a name here or in the console's
    /// settings table, or the Settings page files it under Other.
    #[test]
    fn every_flag_has_a_section_and_a_name() {
        let listed = crate::console::setting_labels();
        let flags = super::super::schema::flags(&crate::config::Cli::command());
        let nameless: Vec<&str> = flags
            .iter()
            .map(|f| f.flag.as_str())
            .filter(|flag| find(flag).is_none() && !listed.iter().any(|(f, _, _)| f == flag))
            .collect();
        assert!(nameless.is_empty(), "no name for {nameless:?}");
        for (flag, _, _) in MORE {
            assert!(
                flags.iter().any(|f| f.flag == *flag),
                "{flag} is not a flag of the relay"
            );
            assert!(
                !listed.iter().any(|(f, _, _)| f == flag),
                "{flag} is named twice"
            );
        }
    }
}
