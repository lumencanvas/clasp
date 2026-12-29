//! The settings held in the console, in `settings.json` in its data
//! folder, with a change being tried and the last one that failed.
//!
//! A change is first a trial: the relay restarts on it, and it becomes the
//! settings in force once the relay has started on it (and, when asked,
//! once an admin keeps it). A trial that does not start, or is not kept in
//! time, is recorded as failed and the relay goes back to the settings in
//! force.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::merge::Settings;

const FILE: &str = "settings.json";

/// A change being tried.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    /// Every setting held once it is in force (not only the change).
    pub settings: Settings,
    pub by: String,
    /// Seconds since the epoch.
    pub at: u64,
    /// Seconds it must be kept within once the relay serves on it, or it
    /// goes back. None: it is kept once the relay has started on it.
    #[serde(default)]
    pub keep_within: Option<u64>,
    /// When that time is up (seconds since the epoch), set once it serves.
    #[serde(default)]
    pub keep_by: Option<u64>,
    /// A start on it began. One that began but never settled died on the
    /// way, and is not tried again.
    #[serde(default)]
    pub tried: bool,
    /// The relay has started on it.
    #[serde(default)]
    pub started: bool,
}

/// A change that did not work, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failed {
    pub settings: Settings,
    pub by: String,
    pub at: u64,
    pub error: String,
}

/// The whole file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Managed {
    /// The settings in force.
    #[serde(default)]
    pub active: Settings,
    #[serde(default)]
    pub trial: Option<Trial>,
    #[serde(default)]
    pub failed: Option<Failed>,
}

impl Managed {
    /// The settings to start on: the trial's while there is one.
    pub fn to_start_on(&self) -> &Settings {
        self.trial
            .as_ref()
            .map(|t| &t.settings)
            .unwrap_or(&self.active)
    }

    /// End the trial as failed, for `error`.
    pub fn fail(&mut self, error: impl Into<String>, now: u64) {
        if let Some(trial) = self.trial.take() {
            self.failed = Some(Failed {
                settings: trial.settings,
                by: trial.by,
                at: now,
                error: error.into(),
            });
        }
    }

    /// Put the trial in force.
    pub fn keep(&mut self) -> bool {
        match self.trial.take() {
            Some(trial) => {
                self.active = trial.settings;
                self.failed = None;
                true
            }
            None => false,
        }
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Read the file in `dir`; an absent file holds nothing.
pub fn load(dir: &Path) -> Result<Managed, String> {
    match std::fs::read_to_string(path(dir)) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path(dir).display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Managed::default()),
        Err(e) => Err(format!("{}: {e}", path(dir).display())),
    }
}

/// Write the file in `dir` in one step, readable by its owner only: it may
/// hold secrets given as settings.
pub fn save(dir: &Path, managed: &Managed) -> Result<(), String> {
    let text = serde_json::to_string_pretty(managed).map_err(|e| e.to_string())?;
    let target = path(dir);
    let temp = dir.join(format!("{FILE}.tmp"));
    let write = || -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    };
    write().map_err(|e| format!("{}: {e}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::merge::Held;

    fn settings(port: &str) -> Settings {
        [("--ws-port".to_string(), Some(Held::One(port.into())))]
            .into_iter()
            .collect()
    }

    #[test]
    fn a_trial_is_kept_or_fails_back_to_the_settings_in_force() {
        let mut m = Managed {
            active: settings("7330"),
            ..Default::default()
        };
        m.trial = Some(Trial {
            settings: settings("7444"),
            by: "admin".into(),
            ..Default::default()
        });
        assert_eq!(m.to_start_on(), &settings("7444"));
        m.fail("port taken", 5);
        assert_eq!(m.to_start_on(), &settings("7330"));
        assert_eq!(m.failed.as_ref().unwrap().error, "port taken");
        m.trial = Some(Trial {
            settings: settings("7555"),
            ..Default::default()
        });
        assert!(m.keep());
        assert_eq!(m.active, settings("7555"));
        assert!(m.failed.is_none(), "a kept change clears the old failure");
        assert!(!m.keep());
    }

    #[test]
    fn the_file_round_trips_and_is_private() {
        let dir = std::env::temp_dir().join(format!("clasp-managed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir).unwrap(), Managed::default());
        let m = Managed {
            active: settings("7444"),
            ..Default::default()
        };
        save(&dir, &m).unwrap();
        assert_eq!(load(&dir).unwrap(), m);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&dir)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
