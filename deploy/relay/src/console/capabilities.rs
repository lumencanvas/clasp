//! What this relay has turned on, by the keys the console knows (see
//! `clasp_console::HostInfo::capabilities`). A key is listed only when the
//! feature is both built in and turned on, so the console never shows a page
//! for something this run cannot do.

use crate::config::RelayConfig;

pub(super) fn capabilities(c: &RelayConfig) -> Vec<String> {
    let on = [
        ("websocket", cfg!(feature = "websocket") && !c.no_websocket),
        ("quic", cfg!(feature = "quic") && c.quic_port.is_some()),
        (
            "mqtt",
            cfg!(feature = "mqtt-server") && c.mqtt_port.is_some(),
        ),
        ("osc", cfg!(feature = "osc-server") && c.osc_port.is_some()),
        ("auth", c.auth_port.is_some()),
        // Keys made in the console are checked only with sign-in on.
        ("keys", c.console.console && c.auth_port.is_some()),
        ("signing_key", c.token_signing_key.is_some()),
        (
            "caps",
            cfg!(feature = "caps") && c.auth_port.is_some() && !c.trust_anchor.is_empty(),
        ),
        (
            "registry",
            cfg!(feature = "registry") && c.auth_port.is_some() && c.registry_db.is_some(),
        ),
        ("app_config", c.app_config.is_some()),
        ("rules", cfg!(feature = "rules") && c.rules.is_some()),
        (
            "bridges",
            cfg!(feature = "bridges") && crate::bridges::file(c).is_some(),
        ),
        ("lenses", cfg!(feature = "lens") && c.lenses.is_some()),
        (
            "journal",
            cfg!(feature = "journal") && (c.journal.is_some() || c.journal_memory),
        ),
        // A journal in a file, which a restart reads back.
        (
            "journal_disk",
            cfg!(feature = "journal") && c.journal.is_some(),
        ),
        ("persist", c.persist.is_some()),
        ("replay", !c.replay_patterns.is_empty()),
        (
            "federation",
            cfg!(feature = "federation") && c.federation_hub.is_some(),
        ),
        // Takes federation leaves: any relay built with federation.
        ("federation_hub", cfg!(feature = "federation")),
        ("cluster", cfg!(feature = "nats") && c.nats_url.is_some()),
        ("tls", c.cert.is_some()),
        (
            "metrics",
            cfg!(feature = "metrics") && c.metrics_port.is_some(),
        ),
        (
            "rendezvous",
            cfg!(feature = "rendezvous") && c.rendezvous_port != 0,
        ),
        ("announce", cfg!(feature = "announce") && c.listen.announce),
    ];
    on.into_iter()
        .filter(|(_, on)| *on)
        .map(|(key, _)| key.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_relay_lists_only_websocket() {
        let caps = capabilities(&RelayConfig::default());
        let mut expected = vec!["websocket"];
        if cfg!(feature = "federation") {
            // Any relay built with federation takes leaves.
            expected.push("federation_hub");
        }
        assert_eq!(caps, expected);
    }

    #[test]
    fn sign_in_and_rules_are_listed_when_turned_on() {
        let config = RelayConfig {
            auth_port: Some(7350),
            rules: Some("rules.json".into()),
            ..RelayConfig::default()
        };
        let caps = capabilities(&config);
        assert!(caps.contains(&"auth".to_string()));
        assert_eq!(caps.contains(&"rules".to_string()), cfg!(feature = "rules"));
    }
}
