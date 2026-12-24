//! Flag combinations the relay refuses, checked before anything connects.

use super::*;

impl RelayConfig {
    /// Check the cluster flags for combinations that cannot work, before
    /// anything connects. Returns a message naming the offending flags.
    pub fn validate_cluster(&self) -> Result<(), String> {
        state_backend::check(
            &self.state_backend,
            self.nats_url.is_some(),
            self.persist.is_some(),
        )?;
        self.state_limits.check_strict(&self.state_backend)?;

        if self.nats_user.is_some() != self.nats_password.is_some() {
            return Err("--nats-user and --nats-password must be given together".into());
        }

        let url_credentials = self
            .nats_url
            .as_deref()
            .and_then(nats_url_credentials)
            .map(|_| "credentials in --nats-url");
        let methods: Vec<&str> = [
            url_credentials,
            self.nats_user
                .as_ref()
                .map(|_| "--nats-user/--nats-password"),
            self.nats_token.as_ref().map(|_| "--nats-token"),
            self.nats_creds.as_ref().map(|_| "--nats-creds"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if methods.len() > 1 {
            return Err(format!(
                "Choose one NATS auth method, got: {}",
                methods.join(", ")
            ));
        }

        if self.nats_url.is_none()
            && (!methods.is_empty()
                || self.nats_tls_ca.is_some()
                || self.nats_require_tls
                || self.nats_max_event_age.is_some())
        {
            return Err("--nats-* options were given without --nats-url".into());
        }

        if self.token_signing_key.is_some() || !self.token_verify_key.is_empty() {
            if self.auth_port.is_none() {
                return Err("--token-signing-key and --token-verify-key need --auth-port".into());
            }
            if self.token_signing_key.is_none() {
                return Err("--token-verify-key needs --token-signing-key".into());
            }
            if !cfg!(feature = "caps") {
                return Err(
                    "--token-signing-key needs a relay built with the `caps` feature".into(),
                );
            }
        }

        for pattern in &self.replay_patterns {
            clasp_core::address::Pattern::compile(pattern)
                .map_err(|e| format!("Invalid --replay-pattern '{}': {}", pattern, e))?;
        }
        if self.replay_stream.is_some() || self.replay_replicas.is_some() {
            if self.replay_patterns.is_empty() {
                return Err("--replay-stream and --replay-replicas need --replay-pattern".into());
            }
            if self.nats_url.is_none() {
                return Err(
                    "--replay-stream and --replay-replicas need --nats-url: without it the event log is in memory"
                        .into(),
                );
            }
        }
        if !self.replay_patterns.is_empty()
            && (self.replay_max_age == 0 || self.replay_max_bytes == 0)
        {
            return Err("--replay-max-age and --replay-max-bytes must be above zero".into());
        }
        if self.replay_replicas == Some(0) {
            return Err("--replay-replicas must be at least 1".into());
        }

        if self.redis_url.is_some() {
            if self.nats_url.is_none() {
                return Err(
                    "--redis-url needs --nats-url: presence routes direct messages over the signal bus"
                        .into(),
                );
            }
            if self.presence_heartbeat == 0 || self.presence_heartbeat >= self.presence_ttl {
                return Err(format!(
                    "--presence-heartbeat ({}s) must be above zero and below --presence-ttl ({}s)",
                    self.presence_heartbeat, self.presence_ttl
                ));
            }
        }

        Ok(())
    }
}
