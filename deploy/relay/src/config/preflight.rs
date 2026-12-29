//! The checks a configuration must pass before the relay starts on it, in
//! one place for the start itself and for a change tried from the console.

use super::RelayConfig;

impl RelayConfig {
    /// Refuse what cannot work; return what is worth a warning.
    pub fn preflight(&self) -> Result<Vec<String>, String> {
        self.validate_cluster()?;
        self.auth.check()?;
        self.listen.check(self.auth_port.is_some())?;
        if let Some(app_config) = &self.app_config {
            app_config.validate()?;
        }
        Ok(self
            .cluster_warnings()
            .into_iter()
            .map(str::to_string)
            .collect())
    }
}
