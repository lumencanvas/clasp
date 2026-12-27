//! The relay's settings, as the console changes them: checked against the
//! settings in force, tried by restarting the relay on them, kept or
//! undone. One change at a time.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use clap::CommandFactory;
use clasp_console::{Changes, Checked, HostConfig, Outcome};

use super::boot::Start;
use super::check::{self, Bound};
use super::file::{self, Trial};
use super::merge::Settings;
use super::schema::{self, Flag};
use super::{restart, view};
use crate::config::{Cli, RelayConfig};

/// How long after a request the relay starts to restart: time for the
/// console's answer to reach the browser.
const RESTART_AFTER: Duration = Duration::from_millis(400);

pub struct ManagedHost {
    pub(super) args: Vec<OsString>,
    pub(super) full: Vec<OsString>,
    pub(super) held: Settings,
    pub(super) dir: PathBuf,
    pub(super) trial_at: Option<u64>,
    pub(super) safe_mode: bool,
    pub(super) notes: Vec<String>,
    pub(super) flags: Vec<Flag>,
    /// When this process started, in milliseconds since the epoch, so the
    /// page can tell a restarted relay from the one it asked.
    pub(super) started_at: u64,
    now: Bound,
    one: Mutex<()>,
}

static HOST: OnceLock<Arc<ManagedHost>> = OnceLock::new();

/// Make the relay's settings changeable from its console.
pub fn install(start: &Start, config: &RelayConfig) {
    let Some(dir) = start.dir.clone() else {
        return;
    };
    let _ = HOST.set(Arc::new(ManagedHost {
        args: start.args.clone(),
        full: start.full.clone(),
        held: start.held.clone(),
        dir,
        trial_at: start.trial_at,
        safe_mode: start.safe_mode,
        notes: start.warnings.clone(),
        flags: schema::flags(&Cli::command()),
        started_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        now: check::bound(config),
        one: Mutex::new(()),
    }));
}

/// The host for the console, when this process installed one.
pub fn host() -> Option<Arc<dyn HostConfig>> {
    HOST.get().map(|h| h.clone() as Arc<dyn HostConfig>)
}

fn restart_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(RESTART_AFTER);
        restart::request();
    });
}

impl ManagedHost {
    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.one.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn base(&self) -> Result<file::Managed, String> {
        file::load(&self.dir)
    }
}

impl HostConfig for ManagedHost {
    fn view(&self) -> serde_json::Value {
        view::view(self, &self.base().unwrap_or_default())
    }

    fn check(&self, changes: &Changes) -> Checked {
        match self.base() {
            Ok(managed) => {
                check::check(&self.flags, &self.args, &managed.active, &self.now, changes).0
            }
            Err(e) => Checked {
                errors: vec![format!("The console's settings could not be read: {e}")],
                ..Default::default()
            },
        }
    }

    fn apply(
        &self,
        changes: &Changes,
        by: &str,
        keep_within: Option<Duration>,
    ) -> Result<Outcome, String> {
        let _one = self.lock();
        let mut managed = self.base()?;
        if managed.trial.is_some() {
            return Err("A change is being tried: keep it or undo it first.".into());
        }
        let (checked, proposal) =
            check::check(&self.flags, &self.args, &managed.active, &self.now, changes);
        let proposal = proposal.ok_or_else(|| checked.errors.join(" "))?;
        if proposal.changed.is_empty() {
            return Err("Nothing changes: these are the settings in force.".into());
        }
        if self.safe_mode {
            managed.active = proposal.settings;
            managed.failed = None;
            file::save(&self.dir, &managed)?;
            return Ok(Outcome {
                restarting: false,
                note: Some(
                    "Saved. The relay is in safe mode: it starts on these settings once it is \
                     started without --console-safe-mode."
                        .into(),
                ),
            });
        }
        // The last change is this one now, whatever became of the one before.
        managed.failed = None;
        managed.trial = Some(Trial {
            settings: proposal.settings,
            by: by.to_string(),
            at: file::now(),
            keep_within: keep_within.map(|d| d.as_secs()),
            ..Default::default()
        });
        file::save(&self.dir, &managed)?;
        if !restart::supported() {
            return Ok(Outcome {
                restarting: false,
                note: Some(
                    "Saved. This system cannot restart the relay by itself: restart it, and it \
                     starts on the change."
                        .into(),
                ),
            });
        }
        restart_soon();
        Ok(Outcome {
            restarting: true,
            note: None,
        })
    }

    fn keep(&self, _by: &str) -> Result<(), String> {
        let _one = self.lock();
        let mut managed = self.base()?;
        let Some(trial) = &managed.trial else {
            return Err("Nothing is being tried.".into());
        };
        if Some(trial.at) != self.trial_at {
            return Err("The relay has not started on the change yet.".into());
        }
        managed.keep();
        file::save(&self.dir, &managed)
    }

    fn undo(&self, _by: &str) -> Result<Outcome, String> {
        let _one = self.lock();
        let mut managed = self.base()?;
        let Some(trial) = managed.trial.take() else {
            return Err("Nothing is being tried.".into());
        };
        file::save(&self.dir, &managed)?;
        // Not started on it yet: dropping it is enough.
        if Some(trial.at) != self.trial_at || !restart::supported() {
            return Ok(Outcome {
                restarting: false,
                note: Some("The change was dropped.".into()),
            });
        }
        restart_soon();
        Ok(Outcome {
            restarting: true,
            note: None,
        })
    }

    fn restart(&self, _by: &str) -> Result<Outcome, String> {
        if !restart::supported() {
            return Err(
                "This system cannot restart the relay by itself: restart it with its service \
                 manager."
                    .into(),
            );
        }
        restart_soon();
        Ok(Outcome {
            restarting: true,
            note: None,
        })
    }
}
