//! Keys made in the console for clients and devices.
//!
//! A key is a token starting `ckey_`. The console shows it once, when it is
//! made, and keeps only its SHA-256 digest with what it grants, in
//! `<data dir>/keys.json` (owner only). The relay puts this store in its
//! validator chain, so a key works the moment it is made, still works after
//! a restart, and stops working the moment it is revoked.

use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, UNIX_EPOCH};

use clasp_core::security::{TokenInfo, TokenValidator, ValidationResult};
use clasp_core::Scope;
use serde::{Deserialize, Serialize};

use crate::files;

pub const PREFIX: &str = "ckey_";
/// Keys kept at most, revoked ones included until forgotten.
const KEYS_MAX: usize = 1000;
const FILE: &str = "keys.json";

/// One key, as kept and as listed. The token itself is never kept.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Key {
    /// Short and stable: the first 12 hex digits of the digest.
    pub id: String,
    /// What it is for, such as "Lighting desk". Shown beside the session;
    /// the session's subject is `ckey:` and the id, so a label cannot take
    /// on someone else's identity in write rules.
    pub label: String,
    pub scopes: Vec<String>,
    pub created_at: u64,
    pub created_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<String>,
    /// SHA-256 of the token, hex.
    #[serde(rename = "digest")]
    pub(crate) digest: String,
}

impl Key {
    /// Usable now: not revoked and not past its expiry.
    pub fn live(&self, now: u64) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|at| at > now)
    }
}

pub struct Keys {
    path: PathBuf,
    keys: RwLock<Vec<Key>>,
    /// One change at a time: held across the file write, so that the lock
    /// every new connection reads is not.
    changing: std::sync::Mutex<()>,
}

/// The digest a key is found by.
pub fn digest(token: &str) -> String {
    crate::secret::hex(token.as_bytes())
}

impl Keys {
    /// Open the store in `data_dir`, creating the directory if needed.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        files::private_dir(data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
        let path = data_dir.join(FILE);
        let keys = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} could not be read: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self {
            path,
            keys: RwLock::new(keys),
            changing: std::sync::Mutex::new(()),
        })
    }

    pub fn list(&self) -> Vec<Key> {
        let mut keys = self.keys.read().unwrap().clone();
        keys.sort_by_key(|k| std::cmp::Reverse(k.created_at));
        keys
    }

    fn save(&self, keys: &[Key]) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(keys).map_err(|e| e.to_string())?;
        files::write_private(&self.path, &bytes)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    /// Make a key. Returns the token, shown once, and what is kept.
    pub fn mint(
        &self,
        label: &str,
        scopes: &[Scope],
        expires_at: Option<u64>,
        by: &str,
    ) -> Result<(String, Key), String> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > 80 {
            return Err("Name the key in 1 to 80 characters.".into());
        }
        if scopes.is_empty() {
            return Err("A key needs at least one scope.".into());
        }
        let now = files::now();
        if expires_at.is_some_and(|at| at <= now) {
            return Err("The expiry is in the past.".into());
        }
        let token = format!("{PREFIX}{}", crate::secret::token());
        let digest = digest(&token);
        let key = Key {
            id: digest[..12].to_string(),
            label: label.to_string(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            created_at: now,
            created_by: by.to_string(),
            expires_at,
            revoked_at: None,
            revoked_by: None,
            digest,
        };
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        if next.len() >= KEYS_MAX {
            return Err(format!(
                "{KEYS_MAX} keys are kept already. Forget revoked ones first."
            ));
        }
        next.push(key.clone());
        self.save(&next)?;
        *self.keys.write().unwrap() = next;
        Ok((token, key))
    }

    /// Stop a key working. Returns it as it now is.
    pub fn revoke(&self, id: &str, by: &str) -> Result<Key, String> {
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let key = next
            .iter_mut()
            .find(|k| k.id == id)
            .ok_or("There is no such key.")?;
        if key.revoked_at.is_none() {
            key.revoked_at = Some(files::now());
            key.revoked_by = Some(by.to_string());
        }
        let key = key.clone();
        self.save(&next)?;
        *self.keys.write().unwrap() = next;
        Ok(key)
    }

    /// Drop a key that no longer works from the list.
    pub fn forget(&self, id: &str) -> Result<Key, String> {
        let now = files::now();
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let at = next
            .iter()
            .position(|k| k.id == id)
            .ok_or("There is no such key.")?;
        if next[at].live(now) {
            return Err("Revoke the key before forgetting it.".into());
        }
        let key = next.remove(at);
        self.save(&next)?;
        *self.keys.write().unwrap() = next;
        Ok(key)
    }

    fn change(&self) -> std::sync::MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What a session's subject names, if it is one of these keys.
    pub fn label_of(&self, subject: &str) -> Option<String> {
        let id = subject.strip_prefix("ckey:")?;
        self.keys
            .read()
            .unwrap()
            .iter()
            .find(|k| k.id == id)
            .map(|k| k.label.clone())
    }

    /// The digest of a key by id, to find the sessions that hold it.
    pub fn digest_of(&self, id: &str) -> Option<String> {
        self.keys
            .read()
            .unwrap()
            .iter()
            .find(|k| k.id == id)
            .map(|k| k.digest.clone())
    }
}

impl TokenValidator for Keys {
    fn validate(&self, token: &str) -> ValidationResult {
        if !token.starts_with(PREFIX) {
            return ValidationResult::NotMyToken;
        }
        let digest = digest(token);
        let keys = self.keys.read().unwrap();
        let Some(key) = keys.iter().find(|k| k.digest == digest) else {
            return ValidationResult::Invalid("unknown key".into());
        };
        if key.revoked_at.is_some() {
            return ValidationResult::Invalid("the key was revoked".into());
        }
        if key.expires_at.is_some_and(|at| at <= files::now()) {
            return ValidationResult::Expired;
        }
        let scopes = key
            .scopes
            .iter()
            .filter_map(|s| Scope::parse(s).ok())
            .collect();
        let mut info = TokenInfo::new(format!("ckey:{}", key.id), scopes);
        info.subject = Some(format!("ckey:{}", key.id));
        info.expires_at = key
            .expires_at
            .map(|at| UNIX_EPOCH + Duration::from_secs(at));
        ValidationResult::Valid(info)
    }

    fn name(&self) -> &str {
        "console keys"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clasp-keys-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn write(path: &str) -> Scope {
        Scope::parse(&format!("write:{path}")).unwrap()
    }

    #[test]
    fn a_key_works_until_revoked_and_survives_a_reopen() {
        let at = dir("revoke");
        let keys = Keys::open(&at).unwrap();
        let (token, key) = keys
            .mint("Lighting desk", &[write("/light/**")], None, "ana")
            .unwrap();
        assert!(token.starts_with(PREFIX));
        let ValidationResult::Valid(info) = keys.validate(&token) else {
            panic!("a new key is valid")
        };
        assert_eq!(info.subject, Some(format!("ckey:{}", key.id)));
        assert_eq!(
            keys.label_of(info.subject.as_deref().unwrap()).as_deref(),
            Some("Lighting desk")
        );
        assert_eq!(info.scopes.len(), 1);

        let reopened = Keys::open(&at).unwrap();
        assert!(matches!(
            reopened.validate(&token),
            ValidationResult::Valid(_)
        ));
        let saved = std::fs::read_to_string(at.join(FILE)).unwrap();
        assert!(!saved.contains(&token), "the token itself is never kept");

        reopened.revoke(&key.id, "ana").unwrap();
        assert!(matches!(
            reopened.validate(&token),
            ValidationResult::Invalid(_)
        ));
        assert!(matches!(
            reopened.validate("cpsk_other"),
            ValidationResult::NotMyToken
        ));
        reopened.forget(&key.id).unwrap();
        assert!(reopened.list().is_empty());
        let _ = std::fs::remove_dir_all(&at);
    }

    #[test]
    fn a_live_key_cannot_be_forgotten_and_an_old_one_expires() {
        let at = dir("forget");
        let keys = Keys::open(&at).unwrap();
        let (_, key) = keys.mint("Sensor", &[write("/s/**")], None, "ana").unwrap();
        assert!(keys.forget(&key.id).is_err());
        assert!(keys
            .mint("Late", &[write("/s/**")], Some(1), "ana")
            .is_err());
        assert!(keys.mint(" ", &[write("/s/**")], None, "ana").is_err());
        assert!(keys.mint("No scope", &[], None, "ana").is_err());
        let _ = std::fs::remove_dir_all(&at);
    }
}
