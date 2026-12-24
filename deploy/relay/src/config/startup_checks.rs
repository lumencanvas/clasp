//! Options the relay refuses at startup because they cannot work. The
//! options a 4.5 relay took and that would have no effect here are read
//! the 4.5 way instead, with a warning (see `legacy.rs`).

use super::RelayConfig;

impl RelayConfig {
    /// Refuse options that cannot work. Returns a message naming them.
    /// Call [`read_as_4x`](Self::read_as_4x) first: it drops or adjusts
    /// the options 4.5 took.
    pub fn validate_startup(&self) -> Result<(), String> {
        if self.mqtt_tls && (self.cert.is_none() || self.key.is_none()) {
            return Err("--mqtt-tls needs --cert and --key".into());
        }
        if self.mqtt_tls && self.mqtt_port.is_none() {
            return Err("--mqtt-tls needs --mqtt-port".into());
        }
        let anonymous = self.listen.anonymous_mqtt_scopes(&self.mqtt_namespace);
        if anonymous.is_some() && self.mqtt_port.is_none() {
            return Err("--allow-anonymous-mqtt and --mqtt-anonymous-scopes need --mqtt-port".into());
        }
        for scope in anonymous.iter().flatten() {
            clasp_core::security::Scope::parse(scope)
                .map_err(|e| format!("--mqtt-anonymous-scopes: {scope}: {e}"))?;
        }
        Ok(())
    }
}
