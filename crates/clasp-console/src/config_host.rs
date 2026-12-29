//! Changing the host's settings from the console. The host knows its
//! settings, checks a change with its own parser and startup checks, and
//! applies it (the relay by trying it and restarting in place); the console
//! checks who may, keeps people signed in across the restart, and audits.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A change to one setting, by its flag (`--ws-port`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Hold this value: true or false for a switch, text for one value, a
    /// list of texts for a flag given once per value, or null for off.
    Set(serde_json::Value),
    /// Stop holding it: the command line's value, or the default, again.
    Reset,
}

pub type Changes = BTreeMap<String, Change>;

/// What a check found.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Checked {
    /// Reasons the host would not start on it. Empty: it would.
    pub errors: Vec<String>,
    /// Things worth knowing that do not stop it.
    pub warnings: Vec<String>,
    /// The command line it would start on, secrets hidden.
    pub command_line: String,
    /// The same as a docker compose service and a systemd unit.
    pub compose: String,
    pub systemd: String,
    /// Changed flags that could cut people off from the console (its own
    /// address, sign-in, TLS): such a change goes back unless kept.
    pub risky: Vec<String>,
    /// Changed flags whose values are secret: audited by name only.
    pub secret: Vec<String>,
}

/// What became of a change.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Outcome {
    /// The host restarts now; the page waits for it to come back.
    pub restarting: bool,
    /// What the person should know, such as that they must restart it.
    pub note: Option<String>,
}

/// A host whose settings the console may change.
pub trait HostConfig: Send + Sync + 'static {
    /// Every setting the console may show, with its value now (secrets
    /// hidden), where that value comes from, and whether it may change it.
    fn view(&self) -> serde_json::Value;

    /// Check `changes` against the settings in force, without applying.
    fn check(&self, changes: &Changes) -> Checked;

    /// Apply `changes` by `by`. With `keep_within`, they go back unless
    /// kept in that time once the host runs on them. May restart the host:
    /// the console has kept its sign-ins by then.
    fn apply(
        &self,
        changes: &Changes,
        by: &str,
        keep_within: Option<Duration>,
    ) -> Result<Outcome, String>;

    /// Keep the change being tried.
    fn keep(&self, by: &str) -> Result<(), String>;

    /// Drop the change being tried and go back to the settings before.
    fn undo(&self, by: &str) -> Result<Outcome, String>;

    /// Restart without changes.
    fn restart(&self, by: &str) -> Result<Outcome, String>;
}
