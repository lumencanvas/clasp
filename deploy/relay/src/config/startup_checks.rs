//! Options the relay refuses at startup because it would otherwise ignore
//! them: a flag for a feature this binary was built without, certificates
//! nothing uses, token options on a relay that checks no tokens, a snapshot
//! interval of zero.

use super::RelayConfig;

impl RelayConfig {
    /// Refuse options that would have no effect. Returns a message naming
    /// them.
    pub fn validate_startup(&self) -> Result<(), String> {
        self.refuse_unbuilt_features()?;

        if (self.cert.is_some() || self.key.is_some())
            && !self.ws_tls
            && self.quic_port.is_none()
            && self.mqtt_port.is_none()
        {
            return Err(
                "--cert and --key are given but nothing uses them: add --ws-tls to serve wss://, \
                 or --quic-port or --mqtt-port"
                    .into(),
            );
        }
        // Without the auth port the relay is open to everyone, which nobody who
        // set up token validation expects.
        if self.auth_port.is_none() {
            for (given, flag) in [
                (!self.trust_anchor.is_empty(), "--trust-anchor"),
                (self.registry_db.is_some(), "--registry-db"),
            ] {
                if given {
                    return Err(format!(
                        "{flag} needs --auth-port: without it the relay checks no tokens and \
                         lets every client in"
                    ));
                }
            }
        }
        if self.persist.is_some() && self.persist_interval == 0 {
            return Err("--persist-interval must be at least 1 second".into());
        }
        Ok(())
    }

    /// An ignored flag can be a security problem (`--trust-anchor`) or lost
    /// data (`--journal`), so the relay stops instead of starting without it.
    fn refuse_unbuilt_features(&self) -> Result<(), String> {
        let journal = self.journal.is_some() || self.journal_memory;
        let federation = self.federation_hub.is_some();
        let flags = [
            (
                self.trust_anchor.is_empty(),
                "--trust-anchor",
                "caps",
                cfg!(feature = "caps"),
            ),
            (
                self.registry_db.is_none(),
                "--registry-db",
                "registry",
                cfg!(feature = "registry"),
            ),
            (!journal, "--journal", "journal", cfg!(feature = "journal")),
            (
                self.rules.is_none(),
                "--rules",
                "rules",
                cfg!(feature = "rules"),
            ),
            (
                self.lenses.is_none(),
                "--lenses",
                "lens",
                cfg!(feature = "lens"),
            ),
            (
                !federation,
                "--federation-hub",
                "federation",
                cfg!(feature = "federation"),
            ),
            (
                self.metrics_port.is_none(),
                "--metrics-port",
                "metrics",
                cfg!(feature = "metrics"),
            ),
            (
                self.quic_port.is_none(),
                "--quic-port",
                "quic",
                cfg!(feature = "quic"),
            ),
            (
                self.mqtt_port.is_none(),
                "--mqtt-port",
                "mqtt-server",
                cfg!(feature = "mqtt-server"),
            ),
            (
                self.osc_port.is_none(),
                "--osc-port",
                "osc-server",
                cfg!(feature = "osc-server"),
            ),
            (
                self.rendezvous_port == 0,
                "--rendezvous-port",
                "rendezvous",
                cfg!(feature = "rendezvous"),
            ),
        ];
        let missing: Vec<(&str, &str)> = flags
            .iter()
            .filter(|(unused, _, _, built)| !unused && !built)
            .map(|(_, flag, feature, _)| (*flag, *feature))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let flags: Vec<&str> = missing.iter().map(|(flag, _)| *flag).collect();
        let features: Vec<&str> = missing.iter().map(|(_, feature)| *feature).collect();
        Err(format!(
            "This relay was built without support for {}. Build it with --features {} (or full), \
             or use the Docker image, which has every feature",
            flags.join(", "),
            features.join(",")
        ))
    }
}
