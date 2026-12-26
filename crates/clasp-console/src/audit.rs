//! A record of everything anyone changed through the console, one JSON
//! line each in `audit.log`. Each entry holds the hash of the one before
//! it, so a removed or edited line breaks the chain where it was.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{files, secret};

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AuditEntry {
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub actor: String,
    pub action: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    pub prev: String,
    pub hash: String,
}

impl AuditEntry {
    fn computed_hash(&self) -> String {
        let mut body = self.clone();
        body.hash = String::new();
        secret::hex(&serde_json::to_vec(&body).unwrap_or_default())
    }
}

pub struct Audit {
    path: PathBuf,
    last: Mutex<String>,
}

impl Audit {
    /// Open `audit.log` in `dir`, continuing its chain.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("audit.log");
        let last = read_entries(&path)
            .last()
            .map(|e| e.hash.clone())
            .unwrap_or_else(|| GENESIS.to_string());
        Self {
            path,
            last: Mutex::new(last),
        }
    }

    /// Add an entry. A failure to write is logged; the action itself has
    /// already happened.
    pub fn record(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        detail: Option<String>,
        ip: Option<String>,
    ) {
        let mut last = self.last.lock().unwrap();
        let mut entry = AuditEntry {
            at: files::now(),
            actor: actor.to_string(),
            action: action.to_string(),
            target: target.to_string(),
            detail,
            ip,
            prev: last.clone(),
            hash: String::new(),
        };
        entry.hash = entry.computed_hash();
        let line = serde_json::to_string(&entry).unwrap_or_default();
        match files::append_private(&self.path, &line) {
            Ok(()) => *last = entry.hash,
            Err(e) => tracing::error!("Console audit log {}: {e}", self.path.display()),
        }
    }

    /// The newest `limit` entries, newest first.
    pub fn recent(&self, limit: usize) -> Vec<AuditEntry> {
        let mut entries = read_entries(&self.path);
        entries.reverse();
        entries.truncate(limit);
        entries
    }

    /// Check the whole chain. The number of entries, or the 1-based line
    /// where it breaks.
    pub fn verify(&self) -> Result<usize, usize> {
        let mut prev = GENESIS.to_string();
        let entries = read_entries(&self.path);
        for (index, entry) in entries.iter().enumerate() {
            if entry.prev != prev || entry.computed_hash() != entry.hash {
                return Err(index + 1);
            }
            prev = entry.hash.clone();
        }
        Ok(entries.len())
    }
}

fn read_entries(path: &Path) -> Vec<AuditEntry> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_chain_and_an_edit_breaks_the_chain() {
        let dir = std::env::temp_dir().join(format!("clasp-console-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        files::private_dir(&dir).unwrap();
        let audit = Audit::open(&dir);
        audit.record("ana", "sign-in", "ana", None, Some("127.0.0.1".into()));
        audit.record("ana", "disconnect", "s-1", Some("slow".into()), None);
        assert_eq!(audit.verify(), Ok(2));
        let reopened = Audit::open(&dir);
        reopened.record("ben", "set", "/a", None, None);
        assert_eq!(reopened.verify(), Ok(3));
        assert_eq!(reopened.recent(1)[0].actor, "ben");

        let log = dir.join("audit.log");
        let text = std::fs::read_to_string(&log)
            .unwrap()
            .replace("\"s-1\"", "\"s-2\"");
        std::fs::write(&log, text).unwrap();
        assert_eq!(reopened.verify(), Err(2));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
