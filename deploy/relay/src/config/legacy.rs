//! 4.5 command lines this relay would otherwise refuse.
//!
//! A relay upgraded from 4.5 with its command line, Docker command or
//! Marketplace setup unchanged starts and behaves as 4.5 did. Each option
//! read the 4.5 way logs a warning that says what it does and which option
//! to use instead. Reading them so is deprecated: a later major version
//! refuses them.

use std::path::{Path, PathBuf};

use super::RelayConfig;
use crate::app_config::AppConfig;

/// Where 4.5 looked for an app config when `--app-config` was not given:
/// it took the one `*.json` file of the first of these that held exactly
/// one.
pub const APP_CONFIG_DIRS: [&str; 2] = ["/etc/clasp", "./config"];

/// What `--token-ttl 0` (no expiry, in 4.5) is read as: a year.
pub const NO_EXPIRY_TOKEN_TTL: u64 = 365 * 24 * 3600;

/// The 4.5 default of `--persist-interval`.
const PERSIST_INTERVAL: u64 = 30;

/// What 4.5 granted a guest, a registered user or a login without an app
/// config.
const FULL_ACCESS: [&str; 2] = ["read:/**", "write:/**"];

impl RelayConfig {
    /// Read the options a 4.5 relay took and this one would refuse as 4.5
    /// read them, and pick up the app config from [`APP_CONFIG_DIRS`] as
    /// 4.5 did when none is given. Returns a warning for each, or an error
    /// if a picked-up app config does not parse (4.5 did not start either).
    pub fn read_as_4x(&mut self) -> Result<Vec<String>, String> {
        let dirs: Vec<PathBuf> = APP_CONFIG_DIRS.iter().map(PathBuf::from).collect();
        self.read_as_4x_from(&dirs)
    }

    /// [`read_as_4x`](Self::read_as_4x), looking for an app config in
    /// `dirs`.
    pub fn read_as_4x_from(&mut self, dirs: &[PathBuf]) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        self.ignore_unbuilt_features(&mut warnings);
        if self.app_config.is_none() {
            if let Some(found) = find_app_config(dirs, &mut warnings) {
                self.app_config = Some(super::read_app_config(&found)?);
                self.app_config_path = Some(found.clone());
                warnings.push(format!(
                    "Using the app config {0}, found without --app-config as 4.5 did. \
                     Pass --app-config {0}: finding it is deprecated",
                    found.display()
                ));
            }
        }
        if (self.cert.is_some() || self.key.is_some())
            && !self.ws_tls
            && !self.mqtt_tls
            && self.quic_port.is_none()
        {
            warnings.push(
                "--cert and --key are not used: give --ws-tls to serve wss://, --mqtt-tls for \
                 MQTT over TLS, or --quic-port"
                    .into(),
            );
        }
        if self.persist.is_some() && self.persist_interval == 0 {
            self.persist_interval = PERSIST_INTERVAL;
            warnings.push(format!(
                "--persist-interval 0 is read as {PERSIST_INTERVAL} seconds (4.5 then wrote \
                 no snapshots until shutdown). Give at least 1"
            ));
        }
        match self.auth_port {
            Some(_) => self.authenticated(&mut warnings),
            None => self.token_options_without_auth(&mut warnings),
        }
        if let Some(app_config) = &self.app_config {
            warnings.extend(app_config.warnings());
        }
        Ok(warnings)
    }

    fn authenticated(&mut self, warnings: &mut Vec<String>) {
        if self.token_ttl == 0 {
            self.token_ttl = NO_EXPIRY_TOKEN_TTL;
            warnings.push(format!(
                "--token-ttl 0 (tokens that never expire, in 4.5) is read as {} days: every \
                 token expires now. Give the lifetime you want",
                NO_EXPIRY_TOKEN_TTL / 86400
            ));
        }
        if self.app_config.is_none() && !(self.auth.no_guest && self.auth.no_register) {
            self.app_config = Some(AppConfig {
                scopes: FULL_ACCESS.iter().map(|s| s.to_string()).collect(),
                write_rules: Vec::new(),
                snapshot_transforms: Vec::new(),
                snapshot_visibility: Vec::new(),
                rate_limits: None,
            });
            warnings.push(
                "--auth-port without an app config: every guest, registered user and login \
                 gets read:/** and write:/**, as in 4.5, so anyone who reaches the auth port \
                 can read and write everything. Pass --app-config with scope templates, or \
                 --no-guest --no-register. This default is deprecated"
                    .into(),
            );
        }
        if self.mqtt_port.is_some() && !self.mqtt_tls && !self.listen.allow_plaintext_mqtt {
            self.listen.allow_plaintext_mqtt = true;
            warnings.push(
                "MQTT on an authenticated relay without TLS: an MQTT client gives its token \
                 as the password, in the clear. Give --mqtt-tls with --cert and --key, or \
                 --allow-plaintext-mqtt to accept it. MQTT clients need a token now (4.5 let \
                 them in without one, with full access; --allow-anonymous-mqtt lets them in \
                 again)"
                    .into(),
            );
        }
        if self.osc_port.is_some() && !self.listen.allow_unauthenticated_osc {
            self.listen.allow_unauthenticated_osc = true;
            warnings.push(
                "OSC takes no tokens: anyone who reaches --osc-port can read and write the \
                 OSC namespace, as in 4.5. Add --allow-unauthenticated-osc to accept it, or \
                 drop --osc-port"
                    .into(),
            );
        }
    }

    /// Token options on a relay that checks no tokens: 4.5 started and let
    /// every client in.
    fn token_options_without_auth(&self, warnings: &mut Vec<String>) {
        for (given, flag) in [
            (!self.trust_anchor.is_empty(), "--trust-anchor"),
            (self.registry_db.is_some(), "--registry-db"),
        ] {
            if given {
                warnings.push(format!(
                    "{flag} has no effect without --auth-port: this relay checks no tokens and \
                     lets every client in, as 4.5 did. Add --auth-port to check them"
                ));
            }
        }
    }

    /// A flag for a feature this binary was built without is dropped, as
    /// 4.5 ignored it.
    fn ignore_unbuilt_features(&mut self, warnings: &mut Vec<String>) {
        let mut ignore = |given: bool, built: bool, flag: &str, feature: &str| {
            if given && !built {
                warnings.push(format!(
                    "{flag} is ignored: this relay was built without the {feature} feature. \
                     Build it with --features {feature} (or full), or use the Docker image, \
                     which has every feature"
                ));
                true
            } else {
                false
            }
        };
        if ignore(
            !self.trust_anchor.is_empty(),
            cfg!(feature = "caps"),
            "--trust-anchor",
            "caps",
        ) {
            self.trust_anchor.clear();
        }
        if ignore(
            self.registry_db.is_some(),
            cfg!(feature = "registry"),
            "--registry-db",
            "registry",
        ) {
            self.registry_db = None;
        }
        let journal = self.journal.is_some() || self.journal_memory;
        if ignore(journal, cfg!(feature = "journal"), "--journal", "journal") {
            self.journal = None;
            self.journal_memory = false;
        }
        if ignore(
            self.rules.is_some(),
            cfg!(feature = "rules"),
            "--rules",
            "rules",
        ) {
            self.rules = None;
        }
        if ignore(
            self.lenses.is_some(),
            cfg!(feature = "lens"),
            "--lenses",
            "lens",
        ) {
            self.lenses = None;
        }
        let federation = self.federation_hub.is_some();
        if ignore(
            federation,
            cfg!(feature = "federation"),
            "--federation-hub",
            "federation",
        ) {
            self.federation_hub = None;
        }
        let metrics = self.metrics_port.is_some();
        if ignore(
            metrics,
            cfg!(feature = "metrics"),
            "--metrics-port",
            "metrics",
        ) {
            self.metrics_port = None;
        }
        if ignore(
            self.quic_port.is_some(),
            cfg!(feature = "quic"),
            "--quic-port",
            "quic",
        ) {
            self.quic_port = None;
        }
        let mqtt = self.mqtt_port.is_some();
        if ignore(
            mqtt,
            cfg!(feature = "mqtt-server"),
            "--mqtt-port",
            "mqtt-server",
        ) {
            self.mqtt_port = None;
        }
        let osc = self.osc_port.is_some();
        if ignore(
            osc,
            cfg!(feature = "osc-server"),
            "--osc-port",
            "osc-server",
        ) {
            self.osc_port = None;
        }
        let rendezvous = self.rendezvous_port != 0;
        if ignore(
            rendezvous,
            cfg!(feature = "rendezvous"),
            "--rendezvous-port",
            "rendezvous",
        ) {
            self.rendezvous_port = 0;
        }
    }
}

/// The app config 4.5 would have used: the one `*.json` file in the first
/// of `dirs` that holds exactly one.
fn find_app_config(dirs: &[PathBuf], warnings: &mut Vec<String>) -> Option<PathBuf> {
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut jsons: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|path| is_json(path))
            .collect();
        match jsons.len() {
            0 => {}
            1 => return jsons.pop(),
            _ => {
                jsons.sort();
                let names: Vec<String> = jsons.iter().map(|p| p.display().to_string()).collect();
                warnings.push(format!(
                    "No app config: {} holds several JSON files ({}), so none is used, as in \
                     4.5. Pass --app-config to use one",
                    dir.display(),
                    names.join(", ")
                ));
            }
        }
    }
    None
}

fn is_json(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|ext| ext == "json")
}

#[cfg(test)]
mod tests;
