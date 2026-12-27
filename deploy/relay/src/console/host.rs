//! The relay as the console's settings page shows it: its listeners, the
//! features built in and turned on, every setting that matters with
//! secrets hidden, a command line that reproduces it, and warnings.

use clasp_console::{Feature, HostInfo, Listener, Note, Setting};

use super::settings::{command_line, rows};
use crate::config::RelayConfig;

pub(crate) fn listeners(c: &RelayConfig) -> Vec<Listener> {
    let signed = c.auth_port.is_some();
    let token = |open: &str| {
        if signed {
            "A token".to_string()
        } else {
            open.to_string()
        }
    };
    let at = |port: u16| format!("{}:{port}", c.host);
    let mut out = Vec::new();
    let mut add = |name: &str, protocol: &str, address: String, protected_by: String| {
        out.push(Listener {
            name: name.into(),
            protocol: protocol.into(),
            address,
            protected_by,
        })
    };
    if !c.no_websocket {
        let name = if c.ws_tls {
            "WebSocket (wss)"
        } else {
            "WebSocket"
        };
        add(
            name,
            "tcp",
            at(c.ws_port),
            token("Nothing: anyone who can reach it"),
        );
    }
    if let Some(port) = c.quic_port.filter(|_| cfg!(feature = "quic")) {
        add(
            "QUIC",
            "udp",
            at(port),
            token("Nothing: anyone who can reach it"),
        );
    }
    if let Some(port) = c.mqtt_port.filter(|_| cfg!(feature = "mqtt-server")) {
        let guard = if signed && c.listen.allow_anonymous_mqtt {
            "A token, or nothing for anonymous clients".to_string()
        } else {
            token("Nothing: anyone who can reach it")
        };
        add(
            if c.mqtt_tls { "MQTT (TLS)" } else { "MQTT" },
            "tcp",
            at(port),
            guard,
        );
    }
    if let Some(port) = c.osc_port.filter(|_| cfg!(feature = "osc-server")) {
        let guard = if c.listen.allow_unauthenticated_osc || !signed {
            "Nothing: OSC has no sign-in"
        } else {
            "Refused: OSC cannot carry a token"
        };
        add("OSC", "udp", at(port), guard.into());
    }
    if let Some(port) = c.auth_port {
        add(
            "Token API",
            "tcp",
            at(port),
            "Issues tokens; admin calls need the admin token".into(),
        );
    }
    if let Some(port) = c.listen.admin_port {
        add(
            "Admin API",
            "tcp",
            format!("{}:{port}", c.listen.admin_host),
            "The admin token".into(),
        );
    }
    if cfg!(feature = "rendezvous") && c.rendezvous_port != 0 {
        add(
            "Rendezvous",
            "tcp",
            at(c.rendezvous_port),
            token("Nothing: discovery only"),
        );
    }
    if let Some(port) = c.health_port {
        add(
            "Health",
            "tcp",
            format!("{}:{port}", c.listen.health_host),
            "Nothing: status only".into(),
        );
    }
    if let Some(port) = c.metrics_port.filter(|_| cfg!(feature = "metrics")) {
        add(
            "Metrics",
            "tcp",
            format!("{}:{port}", c.listen.metrics_host),
            "Nothing: counts only".into(),
        );
    }
    add(
        "Console",
        "tcp",
        c.console.console_bind.to_string(),
        "A console sign-in".into(),
    );
    out
}

fn features(c: &RelayConfig) -> Vec<Feature> {
    let f = |name: &str, description: &str, compiled: bool, enabled: bool, flag: Option<&str>| {
        Feature {
            name: name.into(),
            description: description.into(),
            compiled,
            enabled: compiled && enabled,
            flag: flag.map(Into::into),
        }
    };
    vec![
        f(
            "WebSocket",
            "Browsers, apps and the CLI",
            cfg!(feature = "websocket"),
            !c.no_websocket,
            None,
        ),
        f(
            "QUIC",
            "Native apps over UDP, with TLS",
            cfg!(feature = "quic"),
            c.quic_port.is_some(),
            Some("--quic-port"),
        ),
        f(
            "MQTT",
            "IoT devices and MQTT tools",
            cfg!(feature = "mqtt-server"),
            c.mqtt_port.is_some(),
            Some("--mqtt-port"),
        ),
        f(
            "OSC",
            "Show control and music software",
            cfg!(feature = "osc-server"),
            c.osc_port.is_some(),
            Some("--osc-port"),
        ),
        f(
            "Sign-in",
            "Tokens with scopes for every client",
            true,
            c.auth_port.is_some(),
            Some("--auth-port"),
        ),
        f(
            "Journal",
            "Record writes and replay them after a restart",
            cfg!(feature = "journal"),
            c.journal.is_some() || c.journal_memory,
            Some("--journal"),
        ),
        f(
            "Rules",
            "Server-side automation on signals",
            cfg!(feature = "rules"),
            c.rules.is_some(),
            Some("--rules"),
        ),
        f(
            "Bridges",
            "OSC, Art-Net, sACN, DMX, MQTT and more, run by the relay",
            cfg!(feature = "bridges"),
            crate::bridges::file(c).is_some(),
            Some("--bridges"),
        ),
        f(
            "Lenses",
            "WASM transforms on writes",
            cfg!(feature = "lens"),
            c.lenses.is_some(),
            Some("--lenses"),
        ),
        f(
            "Capability tokens",
            "Delegatable Ed25519 tokens",
            cfg!(feature = "caps"),
            !c.trust_anchor.is_empty(),
            Some("--trust-anchor"),
        ),
        f(
            "Entity registry",
            "Persistent device and user identities",
            cfg!(feature = "registry"),
            c.registry_db.is_some(),
            Some("--registry-db"),
        ),
        f(
            "Federation",
            "Share state with other sites",
            cfg!(feature = "federation"),
            c.federation_hub.is_some(),
            Some("--federation-hub"),
        ),
        f(
            "Cluster",
            "Several relays as one over NATS",
            cfg!(feature = "nats"),
            c.nats_url.is_some(),
            Some("--nats-url"),
        ),
        f(
            "Presence",
            "Direct messages across a cluster, over Redis",
            cfg!(feature = "presence-redis"),
            c.redis_url.is_some(),
            Some("--redis-url"),
        ),
        f(
            "Metrics",
            "Prometheus counters",
            cfg!(feature = "metrics"),
            c.metrics_port.is_some(),
            Some("--metrics-port"),
        ),
        f(
            "Rendezvous",
            "Discovery across networks",
            cfg!(feature = "rendezvous"),
            c.rendezvous_port != 0,
            Some("--rendezvous-port"),
        ),
    ]
}

fn notes(c: &RelayConfig) -> Vec<Note> {
    let mut notes = Vec::new();
    let public = !matches!(c.host.as_str(), "127.0.0.1" | "localhost" | "::1");
    if c.auth_port.is_none() && public {
        notes.push(Note::warn(
            "Anyone who can reach this relay may read and write everything",
            "Sign-in is off (no --auth-port) and it listens beyond this machine. That suits a closed network or a public playground; anything else wants tokens.",
        ));
    }
    if c.auth_port.is_some() && c.listen.allow_anonymous_mqtt && c.mqtt_port.is_some() {
        notes.push(Note::warn(
            "MQTT clients may connect without a token",
            "--allow-anonymous-mqtt gives them the scopes in --mqtt-anonymous-scopes.",
        ));
    }
    if c.console.console_insecure && !c.console.console_bind.ip().is_loopback() {
        notes.push(Note::warn(
            "The console is served over plain HTTP beyond this machine",
            "Passwords and sign-in cookies can be read on the network. Put it behind a TLS proxy, or bind it to 127.0.0.1 and use an SSH tunnel.",
        ));
    }
    if c.persist.is_none() && c.journal.is_none() && c.state_backend == "memory" {
        notes.push(Note {
            level: "info".into(),
            title: "Values are kept in memory only".into(),
            detail: "A restart starts empty. --persist writes a snapshot; --journal records every write.".into(),
        });
    }
    notes
}

/// Everything the console shows about this relay.
pub(super) fn describe(config: &RelayConfig, protocols: &[&str]) -> HostInfo {
    let rows = rows(config);
    let command = command_line(&rows);
    let mut notes = notes(config);
    if protocols.is_empty() {
        notes.push(Note::warn(
            "No client protocol is on",
            "Nothing can connect.",
        ));
    }
    HostInfo {
        product: "clasp-relay".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        listeners: listeners(config),
        features: features(config),
        settings: rows
            .into_iter()
            .map(|r| Setting {
                changed: r.value != r.default,
                section: r.section.into(),
                label: r.label.into(),
                flag: r.flag.into(),
                value: r.value,
            })
            .collect(),
        command_line: Some(command),
        notes,
        capabilities: super::capabilities::capabilities(config),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_appear_and_the_command_line_has_placeholders() {
        let config = RelayConfig {
            nats_url: Some("nats://user:hunter2@nats.lan:4222".into()),
            nats_password: Some("hunter2".into()),
            federation_token: Some("fed-secret".into()),
            auth_port: Some(7350),
            ..Default::default()
        };
        let host = describe(&config, &["websocket"]);
        let text = format!("{host:?}");
        assert!(
            !text.contains("hunter2") && !text.contains("fed-secret"),
            "{text}"
        );
        let command = host.command_line.unwrap();
        assert!(
            command.contains("--nats-password <nats-password>"),
            "{command}"
        );
        assert!(command.contains("--auth-port 7350"));
        assert!(command.ends_with("--console"));
    }

    #[test]
    fn defaults_are_not_marked_changed_and_open_relays_warn() {
        let host = describe(&RelayConfig::default(), &["websocket"]);
        assert!(
            host.settings.iter().all(|s| !s.changed),
            "{:?}",
            host.settings
                .iter()
                .filter(|s| s.changed)
                .collect::<Vec<_>>()
        );
        assert!(host
            .notes
            .iter()
            .any(|n| n.level == "warn" && n.title.contains("Anyone")));
        assert!(host.listeners.iter().any(|l| l.name == "WebSocket"));
    }
}
