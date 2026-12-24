//! Settings that start but work badly in a cluster, logged as warnings at
//! startup.

use super::RelayConfig;

impl RelayConfig {
    /// Warnings for settings that are fine on one relay but not across pods
    /// (`--nats-url`). Empty without `--nats-url`.
    pub fn cluster_warnings(&self) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if self.nats_url.is_none() {
            return warnings;
        }
        // A local snapshot is per pod. In a cluster each pod would restore
        // its own copy and the pods would start out disagreeing.
        if self.persist.is_some() {
            warnings.push(
                "--persist is combined with --nats-url: every pod restores its own local snapshot, \
                 so pods can start with different values and revisions for the same address and \
                 stay diverged until each address is written again. For a cluster, drop --persist \
                 and use shared state (--state-backend defra) instead.",
            );
        }
        // Without a signing key the auth endpoints issue cpsk_ tokens that
        // only this pod's database holds.
        if self.auth_port.is_some() && self.token_signing_key.is_none() {
            warnings.push(
                "--auth-port is combined with --nats-url but no --token-signing-key: tokens from \
                 the auth endpoints are known only to the pod that issued them, so a client that \
                 reconnects to another pod is refused (ERROR 300) and a 5.0 client stops \
                 reconnecting. Give every pod the same --token-signing-key.",
            );
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::RelayConfig;

    fn cluster() -> RelayConfig {
        RelayConfig {
            nats_url: Some("nats://nats:4222".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_single_relay_gets_no_cluster_warnings() {
        let config = RelayConfig {
            auth_port: Some(7350),
            persist: Some("state.json".into()),
            ..Default::default()
        };
        assert!(config.cluster_warnings().is_empty());
    }

    #[test]
    fn auth_in_a_cluster_without_a_signing_key_is_warned_about() {
        let config = RelayConfig {
            auth_port: Some(7350),
            ..cluster()
        };
        let warnings = config.cluster_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("--token-signing-key"),
            "{}",
            warnings[0]
        );

        let signed = RelayConfig {
            token_signing_key: Some("relay.key".into()),
            ..config
        };
        assert!(signed.cluster_warnings().is_empty());
    }

    #[test]
    fn persist_in_a_cluster_is_warned_about() {
        let config = RelayConfig {
            persist: Some("state.json".into()),
            ..cluster()
        };
        let warnings = config.cluster_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("--persist"), "{}", warnings[0]);
    }
}
