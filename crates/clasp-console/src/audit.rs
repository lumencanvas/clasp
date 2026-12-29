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
        chain(&read_entries(&self.path))
    }

    /// One read of the log: the newest `limit` entries the filter lets
    /// through, newest first, how many it lets through, and the people
    /// and actions there are to filter by.
    pub fn page(&self, filter: &AuditFilter, limit: usize) -> AuditPage {
        let all = read_entries(&self.path);
        let intact = chain(&all);
        let mut actors: Vec<String> = all.iter().map(|e| e.actor.clone()).collect();
        actors.sort();
        actors.dedup();
        let mut actions: Vec<String> = all.iter().map(|e| e.action.clone()).collect();
        actions.sort();
        actions.dedup();
        let total = all.len();
        let mut entries: Vec<AuditEntry> = all.into_iter().filter(|e| filter.matches(e)).collect();
        let matching = entries.len();
        entries.reverse();
        entries.truncate(limit);
        AuditPage {
            entries,
            matching,
            total,
            actors,
            actions,
            intact,
        }
    }

    /// Every entry the filter lets through, oldest first, as they are in
    /// the file.
    pub fn matching(&self, filter: &AuditFilter) -> Vec<AuditEntry> {
        read_entries(&self.path)
            .into_iter()
            .filter(|e| filter.matches(e))
            .collect()
    }
}

/// Which entries to show. Each part left out lets every entry through.
#[derive(Clone, Debug, Default)]
pub struct AuditFilter {
    /// Who did it, exactly.
    pub actor: Option<String>,
    /// What they did (`set`, `mint-key`), exactly.
    pub action: Option<String>,
    /// Seconds since the Unix epoch: entries at or after.
    pub since: Option<u64>,
    /// Text in what it was done to, the detail, or the address it came
    /// from, in any case.
    pub find: Option<String>,
}

impl AuditFilter {
    pub fn matches(&self, entry: &AuditEntry) -> bool {
        if self.actor.as_deref().is_some_and(|a| a != entry.actor) {
            return false;
        }
        if self.action.as_deref().is_some_and(|a| a != entry.action) {
            return false;
        }
        if self.since.is_some_and(|since| entry.at < since) {
            return false;
        }
        match &self.find {
            Some(text) => {
                let text = text.to_lowercase();
                [
                    Some(&entry.target),
                    entry.detail.as_ref(),
                    entry.ip.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|field| field.to_lowercase().contains(&text))
            }
            None => true,
        }
    }
}

/// What [`Audit::page`] read.
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    /// Entries the filter let through, before the limit.
    pub matching: usize,
    /// Entries in the log.
    pub total: usize,
    pub actors: Vec<String>,
    pub actions: Vec<String>,
    /// The chain: entries, or the 1-based entry where it breaks.
    pub intact: Result<usize, usize>,
}

fn chain(entries: &[AuditEntry]) -> Result<usize, usize> {
    let mut prev = GENESIS.to_string();
    for (index, entry) in entries.iter().enumerate() {
        if entry.prev != prev || entry.computed_hash() != entry.hash {
            return Err(index + 1);
        }
        prev = entry.hash.clone();
    }
    Ok(entries.len())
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

    #[test]
    fn a_filter_picks_by_who_what_when_and_text() {
        let dir =
            std::env::temp_dir().join(format!("clasp-console-audit-f-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        files::private_dir(&dir).unwrap();
        let audit = Audit::open(&dir);
        audit.record(
            "ana",
            "set",
            "/lights/1",
            Some("0.5".into()),
            Some("10.0.0.2".into()),
        );
        audit.record("ben", "set", "/sound/gain", None, None);
        audit.record("ana", "mint-key", "Lighting desk", None, None);

        let all = audit.page(&AuditFilter::default(), 2);
        assert_eq!((all.entries.len(), all.matching, all.total), (2, 3, 3));
        assert_eq!(all.entries[0].action, "mint-key");
        assert_eq!(all.actors, ["ana", "ben"]);
        assert_eq!(all.actions, ["mint-key", "set"]);
        assert_eq!(all.intact, Ok(3));

        let ana_sets = AuditFilter {
            actor: Some("ana".into()),
            action: Some("set".into()),
            ..Default::default()
        };
        assert_eq!(audit.page(&ana_sets, 10).matching, 1);
        let by_text = AuditFilter {
            find: Some("LIGHTING".into()),
            ..Default::default()
        };
        assert_eq!(audit.matching(&by_text).len(), 1);
        let by_ip = AuditFilter {
            find: Some("10.0.0".into()),
            ..Default::default()
        };
        assert_eq!(audit.matching(&by_ip)[0].target, "/lights/1");
        let later = AuditFilter {
            since: Some(u64::MAX),
            ..Default::default()
        };
        assert!(audit.matching(&later).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
