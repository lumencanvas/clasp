//! The application's own rules, for the App rules page: who may write
//! where and which values a client sees, as the host's app config file
//! says. The host holds the file and decides writes by it (the relay with
//! `--app-config`); the console shows it, tries a write against it without
//! writing, and hands the host a new one to use from its next start.

use std::collections::BTreeMap;

use serde::Serialize;

/// The app config as the host holds it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct AppView {
    /// The file it was read from. None when the host was given it another
    /// way, or has none.
    pub file: Option<String>,
    /// The app config in force since the host started, with every default
    /// filled in. None when there is none.
    pub in_force: Option<serde_json::Value>,
    /// The file holds something other than what is in force: the host uses
    /// it from its next start.
    pub file_changed: bool,
    /// Why the file, as it is now, could not be used.
    pub file_problem: Option<String>,
    /// Things worth fixing in what is in force.
    pub warnings: Vec<String>,
}

/// How the write rules decide one write.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct TriedWrite {
    /// The first write rule whose path matches, by index. None: no rule
    /// covers the address, so the write goes through.
    pub rule: Option<usize>,
    /// The named segments of that rule's path, as the address fills them.
    pub captures: BTreeMap<String, String>,
    /// Checks that always run, in order.
    pub pre_checks: Vec<CheckVerdict>,
    /// The rule's checks, in order. Empty when not reached: see `skipped`.
    pub checks: Vec<CheckVerdict>,
    pub skipped: Option<String>,
    pub passed: bool,
    /// What the writer is told when refused.
    pub told: Option<String>,
    /// The scopes a token from the sign-in endpoints gives this user, from
    /// the app config's templates. None: it has no templates, or no user
    /// was named.
    pub scopes: Option<Vec<String>>,
    /// The first of those scopes that lets the user set a value at the
    /// address. None with `scopes`: the token may not write there at all.
    pub scope: Option<String>,
}

/// One check's verdict.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct CheckVerdict {
    pub passed: bool,
    /// Why it refused, naming the state it read.
    pub detail: Option<String>,
}

/// A host with an app config.
pub trait HostAppConfig: Send + Sync {
    /// What is in force, and what the file holds now.
    fn view(&self) -> AppView;

    /// Decide a write of `value` at `address` by the user `subject` (None:
    /// a token that names nobody) against the state held now. Nothing is
    /// written.
    fn try_write(
        &self,
        subject: Option<&str>,
        address: &str,
        value: serde_json::Value,
    ) -> TriedWrite;

    /// Read `text` as an app config: the warnings it has, or why the host
    /// could not use it.
    fn check(&self, text: &str) -> Result<Vec<String>, String>;

    /// Put `text` in the app config file, once [`check`](Self::check)
    /// passes. The host uses it from its next start.
    fn save(&self, text: &str) -> Result<(), String>;
}
