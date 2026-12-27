//! What a host can tell the Diagnostics page beyond what the router knows:
//! checks only it can run (do its listeners answer, when does its
//! certificate end, can it write its files), its log level, its metrics
//! and the warnings it logged lately.
//!
//! Every method but [`checks`](HostDiagnostics::checks) has a default that
//! says the host does not have it, and the page says so.

use std::path::Path;

use serde::Serialize;

use crate::history_host::Answer;

/// How a check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Ok,
    /// Works, but wants a look.
    Warn,
    /// Broken, or about to be.
    Bad,
    /// Not in use here, so there was nothing to check.
    Off,
}

/// One health check and what to do about it.
#[derive(Clone, Debug, Serialize)]
pub struct Check {
    /// Stable, such as `listener-websocket`.
    pub id: String,
    /// The group it shows in, such as `Ways in` or `Files`.
    pub group: String,
    /// What was checked, such as `WebSocket answers on 0.0.0.0:7330`.
    pub title: String,
    pub state: CheckState,
    /// What was found, in plain words.
    pub detail: String,
    /// What to do, when something needs doing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// The flag it is about, for a link to its setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
}

impl Check {
    pub fn new(
        id: impl Into<String>,
        group: impl Into<String>,
        title: impl Into<String>,
        state: CheckState,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            group: group.into(),
            title: title.into(),
            state,
            detail: detail.into(),
            fix: None,
            flag: None,
        }
    }

    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    pub fn flag(mut self, flag: impl Into<String>) -> Self {
        self.flag = Some(flag.into());
        self
    }
}

/// The log filter, as `RUST_LOG` spells it.
#[derive(Clone, Debug, Serialize)]
pub struct LogLevel {
    /// In effect now.
    pub current: String,
    /// What the process started with, which a restart goes back to.
    pub started: String,
}

/// A warning or error the host logged.
#[derive(Clone, Debug, Serialize)]
pub struct LogLine {
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    /// `WARN` or `ERROR`.
    pub level: String,
    /// The module that logged it.
    pub target: String,
    pub message: String,
}

/// See the [module documentation](self).
pub trait HostDiagnostics: Send + Sync + 'static {
    /// Run the host's own checks.
    fn checks(&self) -> Answer<Vec<Check>>;

    /// The log filter, when the host can change it while it runs.
    fn log_level(&self) -> Option<LogLevel> {
        None
    }

    /// Change the log filter until the host restarts. Refused with the
    /// reason in plain words.
    fn set_log_level(&self, _filter: &str) -> Result<LogLevel, String> {
        Err("This host cannot change its log level while it runs.".into())
    }

    /// The host's metrics in the Prometheus text format, when it records
    /// them.
    fn metrics(&self) -> Option<String> {
        None
    }

    /// The warnings and errors it logged lately, newest first, or `None`
    /// when it keeps none.
    fn warnings(&self) -> Option<Vec<LogLine>> {
        None
    }
}

/// Below this much free space where a file lives, a check warns.
pub const DISK_LOW_BYTES: u64 = 1024 * 1024 * 1024;
/// Below this, it fails.
pub const DISK_FULL_BYTES: u64 = 100 * 1024 * 1024;

/// Checks for a folder the host writes into, `what` in plain words: can a
/// file be made there, and is there room. `flag` is the setting that
/// names it.
pub fn folder_checks(id: &str, what: &str, folder: &Path, flag: &str) -> Vec<Check> {
    let shown = std::fs::canonicalize(folder)
        .unwrap_or_else(|_| folder.to_path_buf())
        .display()
        .to_string();
    let writable = match probe_write(folder) {
        Ok(()) => Check::new(
            format!("{id}-writable"),
            "Files",
            format!("{what} can be written"),
            CheckState::Ok,
            format!("A file was made and removed in {shown}."),
        ),
        Err(error) => Check::new(
            format!("{id}-writable"),
            "Files",
            format!("{what} can be written"),
            CheckState::Bad,
            format!("Could not make a file in {shown}: {error}"),
        )
        .fix(format!(
            "Give the user the relay runs as write access to {shown}, or point {flag} somewhere it can write."
        )),
    }
    .flag(flag);
    let mut checks = vec![writable];
    if let Some(free) = free_bytes(folder) {
        let state = if free < DISK_FULL_BYTES {
            CheckState::Bad
        } else if free < DISK_LOW_BYTES {
            CheckState::Warn
        } else {
            CheckState::Ok
        };
        let mut check = Check::new(
            format!("{id}-disk"),
            "Files",
            format!("Room on the disk for {}", lower_first(what)),
            state,
            format!("{} free where {shown} is.", bytes(free)),
        )
        .flag(flag);
        if state != CheckState::Ok {
            check = check.fix(
                "Free some space on that disk, or move the file to a bigger one. A full disk stops writes.",
            );
        }
        checks.push(check);
    }
    checks
}

/// Make and remove a file in `folder`.
fn probe_write(folder: &Path) -> std::io::Result<()> {
    let probe = folder.join(format!(".clasp-write-check-{}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    std::fs::remove_file(&probe)
}

/// Free bytes for an unprivileged user on the disk holding `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    imp::free_bytes(path)
}

#[cfg(unix)]
mod imp {
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub(super) fn free_bytes(path: &Path) -> Option<u64> {
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: statvfs fills the struct it is given from a path that is
        // a valid C string, and nothing else.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        Some(stat.f_bavail as u64 * stat.f_frsize as u64)
    }
}

#[cfg(not(unix))]
mod imp {
    pub(super) fn free_bytes(_path: &std::path::Path) -> Option<u64> {
        None
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn bytes(n: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if n as f64 >= GIB {
        format!("{:.1} GB", n as f64 / GIB)
    } else {
        format!("{:.0} MB", n as f64 / MIB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("clasp-console-diag-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_writable_folder_passes_and_reports_its_disk() {
        let dir = scratch("ok");
        let checks = folder_checks("journal", "The journal", &dir, "--journal");
        assert_eq!(checks[0].state, CheckState::Ok, "{:?}", checks[0]);
        assert_eq!(checks[0].flag.as_deref(), Some("--journal"));
        if cfg!(unix) {
            assert_eq!(checks.len(), 2);
            assert!(
                checks[1].title.contains("the journal"),
                "{}",
                checks[1].title
            );
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_folder_fails_with_a_fix() {
        let dir = scratch("gone");
        let gone = dir.join("not-there");
        let checks = folder_checks("persist", "The snapshot", &gone, "--persist");
        assert_eq!(checks[0].state, CheckState::Bad);
        assert!(checks[0].fix.as_deref().unwrap().contains("--persist"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
