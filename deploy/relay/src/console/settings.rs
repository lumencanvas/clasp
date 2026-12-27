//! The relay's settings for the console: each one with its value now and
//! by default, secrets hidden, and the command line that reproduces them.

use crate::config::{redact_url, RelayConfig};

const HIDDEN: &str = "(hidden)";

/// One setting: its value now and by default. Flags that take no value
/// show `on` or `off`.
pub(super) struct Row {
    pub(super) section: &'static str,
    pub(super) label: &'static str,
    pub(super) flag: &'static str,
    pub(super) value: String,
    pub(super) default: String,
    pub(super) secret: bool,
    pub(super) switch: bool,
}

fn row(
    section: &'static str,
    label: &'static str,
    flag: &'static str,
    value: impl ToString,
    default: impl ToString,
) -> Row {
    Row {
        section,
        label,
        flag,
        value: value.to_string(),
        default: default.to_string(),
        secret: false,
        switch: false,
    }
}

fn switch(section: &'static str, label: &'static str, flag: &'static str, on: bool) -> Row {
    Row {
        switch: true,
        ..row(section, label, flag, if on { "on" } else { "off" }, "off")
    }
}

fn opt<T: ToString>(value: &Option<T>) -> String {
    value
        .as_ref()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "off".to_string())
}

/// Where the bridges are kept with no `--bridges`.
fn bridges_default(c: &RelayConfig) -> &'static str {
    if c.console.console {
        "the console's data folder"
    } else {
        "off"
    }
}

fn path(value: &Option<std::path::PathBuf>) -> String {
    value
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "off".to_string())
}

/// A setting whose value is a secret: shown as set or not.
fn secret(section: &'static str, label: &'static str, flag: &'static str, set: bool) -> Row {
    Row {
        secret: set,
        ..row(
            section,
            label,
            flag,
            if set { HIDDEN } else { "off" },
            "off",
        )
    }
}

pub(super) fn rows(c: &RelayConfig) -> Vec<Row> {
    let d = RelayConfig::default();
    vec![
        row("Server", "Name clients see", "--name", &c.name, &d.name),
        row("Server", "Listen host", "--host", &c.host, &d.host),
        row(
            "Server",
            "WebSocket port",
            "--ws-port",
            c.ws_port,
            d.ws_port,
        ),
        switch("Server", "WebSocket off", "--no-websocket", c.no_websocket),
        switch("Server", "WebSocket over TLS", "--ws-tls", c.ws_tls),
        row(
            "Server",
            "Clients at once",
            "--max-sessions",
            c.max_sessions,
            d.max_sessions,
        ),
        row(
            "Server",
            "Idle client timeout, s",
            "--session-timeout",
            c.session_timeout,
            d.session_timeout,
        ),
        row(
            "Server",
            "Subscriptions per client",
            "--max-subscriptions",
            c.max_subscriptions,
            d.max_subscriptions,
        ),
        row(
            "Server",
            "Send queue per client, bytes",
            "--max-queued-bytes",
            c.max_queued_bytes,
            d.max_queued_bytes,
        ),
        row(
            "Server",
            "Send queue per client, messages",
            "--max-queued-messages",
            c.max_queued_messages,
            d.max_queued_messages,
        ),
        row(
            "Server",
            "Drain on shutdown, s",
            "--drain-timeout",
            c.drain_timeout.as_secs(),
            d.drain_timeout.as_secs(),
        ),
        row(
            "Access",
            "Token API port (turns sign-in on)",
            "--auth-port",
            opt(&c.auth_port),
            "off",
        ),
        row(
            "Access",
            "Token lifetime, s",
            "--token-ttl",
            c.token_ttl,
            d.token_ttl,
        ),
        row(
            "Access",
            "Token recheck, s",
            "--token-recheck",
            c.token_recheck,
            d.token_recheck,
        ),
        secret(
            "Access",
            "Admin token file",
            "--admin-token",
            c.admin_token.is_some(),
        ),
        row(
            "Access",
            "CORS origins for the token API",
            "--cors-origin",
            c.cors_origin.clone().unwrap_or_else(|| "any".into()),
            "any",
        ),
        switch("Access", "No guest tokens", "--no-guest", c.auth.no_guest),
        switch(
            "Access",
            "No self registration",
            "--no-register",
            c.auth.no_register,
        ),
        secret(
            "Access",
            "Token signing key",
            "--token-signing-key",
            c.token_signing_key.is_some(),
        ),
        row(
            "Protocols",
            "QUIC port",
            "--quic-port",
            opt(&c.quic_port),
            "off",
        ),
        row(
            "Protocols",
            "MQTT port",
            "--mqtt-port",
            opt(&c.mqtt_port),
            "off",
        ),
        row(
            "Protocols",
            "MQTT namespace",
            "--mqtt-namespace",
            &c.mqtt_namespace,
            &d.mqtt_namespace,
        ),
        switch("Protocols", "MQTT over TLS", "--mqtt-tls", c.mqtt_tls),
        switch(
            "Protocols",
            "Anonymous MQTT clients",
            "--allow-anonymous-mqtt",
            c.listen.allow_anonymous_mqtt,
        ),
        row(
            "Protocols",
            "OSC port",
            "--osc-port",
            opt(&c.osc_port),
            "off",
        ),
        row(
            "Protocols",
            "OSC namespace",
            "--osc-namespace",
            &c.osc_namespace,
            &d.osc_namespace,
        ),
        switch(
            "Protocols",
            "OSC without sign-in",
            "--allow-unauthenticated-osc",
            c.listen.allow_unauthenticated_osc,
        ),
        switch("State", "Values never expire", "--no-ttl", c.no_ttl),
        row(
            "State",
            "Value lifetime, s",
            "--param-ttl",
            c.param_ttl,
            d.param_ttl,
        ),
        row(
            "State",
            "Signal lifetime, s",
            "--signal-ttl",
            c.signal_ttl,
            d.signal_ttl,
        ),
        row(
            "State",
            "State backend",
            "--state-backend",
            &c.state_backend,
            &d.state_backend,
        ),
        row(
            "State",
            "Snapshot file",
            "--persist",
            path(&c.persist),
            "off",
        ),
        row(
            "State",
            "Snapshot every, s",
            "--persist-interval",
            c.persist_interval,
            d.persist_interval,
        ),
        row("State", "Journal", "--journal", path(&c.journal), "off"),
        switch(
            "State",
            "Journal in memory",
            "--journal-memory",
            c.journal_memory,
        ),
        row("State", "Rules file", "--rules", path(&c.rules), "off"),
        row(
            "State",
            "Bridges file",
            "--bridges",
            c.bridges
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| bridges_default(c).into()),
            bridges_default(c),
        ),
        row(
            "Cluster",
            "Pod id",
            "--pod-id",
            c.pod_id.clone().unwrap_or_else(|| "generated".into()),
            "generated",
        ),
        row(
            "Cluster",
            "NATS",
            "--nats-url",
            c.nats_url
                .as_deref()
                .map(redact_url)
                .unwrap_or_else(|| "off".into()),
            "off",
        ),
        secret(
            "Cluster",
            "NATS password",
            "--nats-password",
            c.nats_password.is_some(),
        ),
        secret(
            "Cluster",
            "NATS token",
            "--nats-token",
            c.nats_token.is_some(),
        ),
        row(
            "Cluster",
            "Redis presence",
            "--redis-url",
            c.redis_url
                .as_deref()
                .map(redact_url)
                .unwrap_or_else(|| "off".into()),
            "off",
        ),
        row(
            "Federation",
            "Hub",
            "--federation-hub",
            opt(&c.federation_hub),
            "off",
        ),
        row(
            "Federation",
            "Site id",
            "--federation-id",
            opt(&c.federation_id),
            "off",
        ),
        secret(
            "Federation",
            "Federation token",
            "--federation-token",
            c.federation_token.is_some(),
        ),
        row(
            "Observability",
            "Health port",
            "--health-port",
            opt(&c.health_port),
            "off",
        ),
        row(
            "Observability",
            "Metrics port",
            "--metrics-port",
            opt(&c.metrics_port),
            "off",
        ),
    ]
}

/// Each setting the page names, by flag: (flag, section, label).
pub(crate) fn labels() -> Vec<(&'static str, &'static str, &'static str)> {
    rows(&RelayConfig::default())
        .into_iter()
        .map(|r| (r.flag, r.section, r.label))
        .collect()
}

/// The relay's command line for this configuration, secrets as placeholders.
pub(super) fn command_line(rows: &[Row]) -> String {
    let mut parts = vec!["clasp-relay".to_string()];
    for r in rows.iter().filter(|r| r.value != r.default) {
        if r.switch {
            parts.push(r.flag.to_string());
        } else if r.secret || r.value == HIDDEN {
            parts.push(format!("{} <{}>", r.flag, r.flag.trim_start_matches("--")));
        } else if r.value.contains(' ') || r.value.contains('"') {
            parts.push(format!("{} {:?}", r.flag, r.value));
        } else {
            parts.push(format!("{} {}", r.flag, r.value));
        }
    }
    parts.push("--console".to_string());
    parts.join(" \\\n  ")
}
