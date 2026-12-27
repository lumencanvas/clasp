//! Starting on the settings held in the console, and trying a change:
//! a trial that does not start goes back to the settings in force, and one
//! that must be kept goes back when it is not kept in time.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Parser;

use super::check;
use super::file::{self, Managed};
use super::merge::Settings;
use super::restart;
use crate::config::{Cli, RelayConfig};

/// How long a trial must serve before it counts as started: binding the
/// listeners happens after the relay reports ready.
const SETTLE: Duration = Duration::from_secs(5);

/// What the start was made of, kept for checking changes and restarting.
pub struct Start {
    /// The arguments the process was given, program first.
    pub args: Vec<OsString>,
    /// The command line it parsed: `args` with the held settings over them.
    pub full: Vec<OsString>,
    /// The settings it started on.
    pub held: Settings,
    /// The console's data folder, when settings may be held there.
    pub dir: Option<PathBuf>,
    /// The trial it started on, by the time it was made.
    pub trial_at: Option<u64>,
    /// Started with --console-safe-mode.
    pub safe_mode: bool,
    /// Things to log once logging is up: (is a warning, text).
    pub notes: Vec<(bool, String)>,
    /// The warnings the Settings page shows too: those no banner of its
    /// own (a trial, a failed one, safe mode) covers.
    pub warnings: Vec<String>,
}

impl Start {
    pub fn log_notes(&self) {
        for (warn, note) in &self.notes {
            if *warn {
                tracing::warn!("{note}");
            } else {
                tracing::info!("{note}");
            }
        }
    }

    fn note(&mut self, warn: bool, text: impl Into<String>) {
        self.notes.push((warn, text.into()));
    }

    /// A warning for the log and the Settings page.
    fn warn(&mut self, text: String) {
        self.warnings.push(text.clone());
        self.note(true, text);
    }

    fn save(&mut self, dir: &Path, managed: &Managed) {
        if let Err(e) = file::save(dir, managed) {
            self.warn(format!("Could not write the console's settings: {e}"));
        }
    }

    /// Start on `settings`, if they parse.
    fn on(&mut self, settings: &Settings) -> Result<Cli, String> {
        let (full, cli) = check::parse(&self.args, settings)?;
        self.full = full;
        self.held = settings.clone();
        Ok(cli)
    }
}

/// Parse the command line, with the settings held in the console over it.
/// Exits on --help, --version and a command line that does not parse, as
/// before.
pub fn boot(args: Vec<OsString>) -> (Cli, Start) {
    let cli = Cli::parse_from(&args);
    let mut start = Start {
        full: args.clone(),
        args,
        held: Settings::new(),
        dir: None,
        trial_at: None,
        safe_mode: false,
        notes: Vec::new(),
        warnings: Vec::new(),
    };
    let console = &cli.console;
    if !console.console || console.console_reset_password.is_some() {
        return (cli, start);
    }
    let dir = console.console_data.clone();
    start.dir = Some(dir.clone());
    if console.console_safe_mode {
        start.safe_mode = true;
        start.note(
            true,
            "Safe mode: starting on the command line alone. Settings changed in the console are \
             saved for the next start without --console-safe-mode",
        );
        return (cli, start);
    }
    let mut managed = match file::load(&dir) {
        Ok(managed) => managed,
        Err(e) => {
            start.warn(format!(
                "The console's settings could not be read ({e}); starting on the command line alone"
            ));
            return (cli, start);
        }
    };
    if settle_old_trial(&mut managed) {
        start.save(&dir, &managed);
    }
    if let Some(trial) = managed.trial.clone() {
        match start.on(&trial.settings) {
            Ok(tried) => {
                if let Some(t) = managed.trial.as_mut() {
                    t.tried = true;
                }
                start.save(&dir, &managed);
                start.trial_at = Some(trial.at);
                start.note(
                    false,
                    format!("Trying the settings changed in the console by {}", trial.by),
                );
                return (tried, start);
            }
            Err(e) => {
                managed.fail(e, file::now());
                start.save(&dir, &managed);
                start.note(
                    true,
                    "The settings being tried do not parse; back to the settings before",
                );
            }
        }
    }
    if managed.active.is_empty() {
        return (cli, start);
    }
    match start.on(&managed.active.clone()) {
        Ok(held) => {
            let n = managed.active.len();
            start.note(
                false,
                format!("{n} setting(s) set in the console are in force"),
            );
            (held, start)
        }
        Err(e) => {
            start.full = start.args.clone();
            start.held = Settings::new();
            start.warn(format!(
                "The settings set in the console do not work ({e}); starting on the command \
                 line alone. Change them in the console, or start with --console-safe-mode"
            ));
            (cli, start)
        }
    }
}

/// A trial left from the last run. One that started and needed no keeping
/// is in force; one not kept in time, or whose start died before it
/// settled, has failed. True if it changed.
fn settle_old_trial(managed: &mut Managed) -> bool {
    let Some(trial) = &managed.trial else {
        return false;
    };
    let now = file::now();
    match (trial.started, trial.keep_within, trial.keep_by) {
        (false, _, _) if trial.tried => {
            managed.fail("the relay stopped while starting on it", now);
            true
        }
        (false, _, _) => false,
        (true, None, _) => managed.keep(),
        (true, Some(_), Some(by)) if now >= by => {
            managed.fail("it was not kept in time", now);
            true
        }
        (true, Some(_), _) => false,
    }
}

/// End the trial as failed for `error` and start again on the settings
/// in force. Returns only if that is not possible.
fn fail_and_restart<G>(start: &Start, error: &str, log_guard: G) -> anyhow::Error {
    if let Some(dir) = &start.dir {
        let ended = file::load(dir).and_then(|mut managed| {
            managed.fail(error, file::now());
            file::save(dir, &managed)
        });
        if let Err(e) = ended {
            return anyhow::anyhow!("{error} (and the trial could not be ended: {e})");
        }
    }
    tracing::warn!("The settings being tried did not start ({error}); going back");
    restart::prepare();
    drop(log_guard);
    restart::exec(&start.args)
}

/// Mark the trial as started; keep it when it needs no keeping, otherwise
/// start the time it has to be kept within.
fn started(start: &Start) {
    let (Some(dir), Some(at)) = (start.dir.clone(), start.trial_at) else {
        return;
    };
    let Ok(mut managed) = file::load(&dir) else {
        return;
    };
    // Kept already, from the console, before it settled.
    let Some(trial) = managed.trial.as_mut().filter(|t| t.at == at) else {
        return;
    };
    trial.started = true;
    let mut wait = None;
    match trial.keep_within {
        None => {
            managed.keep();
            tracing::info!("The settings changed in the console started and are in force");
        }
        Some(within) => {
            let by = *trial.keep_by.get_or_insert(file::now() + within);
            wait = Some(by.saturating_sub(file::now()));
            tracing::info!(
                "The settings changed in the console started; keep them in the console within \
                 {within} s or they go back"
            );
        }
    }
    if let Err(e) = file::save(&dir, &managed) {
        tracing::warn!("Could not write the console's settings: {e}");
    }
    if let Some(wait) = wait {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let Ok(mut managed) = file::load(&dir) else {
                return;
            };
            if managed.trial.as_ref().map(|t| t.at) != Some(at) {
                return;
            }
            managed.fail("it was not kept in time", file::now());
            if file::save(&dir, &managed).is_ok() {
                tracing::warn!("The settings being tried were not kept in time; going back");
                restart::request();
            }
        });
    }
}

/// Run the relay on `config`, with a trial's safety net, then restart if
/// the console asked for it. `log_guard` is dropped before a restart, so
/// the last lines are written.
pub async fn serve<G>(
    start: Start,
    config: Result<RelayConfig, String>,
    log_guard: G,
) -> anyhow::Result<()> {
    let config = match config {
        Ok(config) => config,
        Err(e) if start.trial_at.is_some() => return Err(fail_and_restart(&start, &e, log_guard)),
        Err(e) => return Err(anyhow::Error::msg(e)),
    };
    if start.dir.is_some() {
        super::host::install(&start, &config);
    }
    let run = crate::server::run(config);
    tokio::pin!(run);
    if start.trial_at.is_some() {
        let settled = async {
            restart::until_serving().await;
            tokio::time::sleep(SETTLE).await;
        };
        tokio::select! {
            result = &mut run => {
                if let Err(e) = result {
                    return Err(fail_and_restart(&start, &format!("{e:#}"), log_guard));
                }
                return finish(&start, log_guard);
            }
            _ = settled => started(&start),
        }
    }
    run.await?;
    finish(&start, log_guard)
}

fn finish<G>(start: &Start, log_guard: G) -> anyhow::Result<()> {
    if !restart::requested() {
        return Ok(());
    }
    tracing::info!("Restarting on the settings set in the console");
    restart::prepare();
    drop(log_guard);
    Err(restart::exec(&start.args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::file::Trial;
    use crate::managed::merge::Held;

    fn with_trial(trial: Trial) -> Managed {
        Managed {
            active: [("--name".to_string(), Some(Held::One("in force".into())))]
                .into_iter()
                .collect(),
            trial: Some(trial),
            failed: None,
        }
    }

    #[test]
    fn an_old_trial_is_kept_failed_or_tried_again() {
        let mut m = with_trial(Trial {
            started: true,
            ..Default::default()
        });
        assert!(settle_old_trial(&mut m));
        assert!(
            m.trial.is_none() && m.failed.is_none(),
            "started, nothing to keep"
        );

        let mut m = with_trial(Trial {
            started: true,
            keep_within: Some(120),
            keep_by: Some(1),
            ..Default::default()
        });
        assert!(settle_old_trial(&mut m));
        assert_eq!(m.failed.unwrap().error, "it was not kept in time");

        let mut m = with_trial(Trial {
            tried: true,
            ..Default::default()
        });
        assert!(settle_old_trial(&mut m), "a start that died is not retried");
        assert!(m.trial.is_none());

        let mut m = with_trial(Trial::default());
        assert!(!settle_old_trial(&mut m), "not tried yet: try it");
        let mut m = with_trial(Trial {
            started: true,
            keep_within: Some(120),
            keep_by: Some(file::now() + 60),
            ..Default::default()
        });
        assert!(!settle_old_trial(&mut m), "still in its time to be kept");
    }
}
