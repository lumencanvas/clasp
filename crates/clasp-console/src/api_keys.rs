//! Keys for scripts that call the console's own API.
//!
//! A key is a token starting `clasp_ck_`, sent as `Authorization: Bearer`.
//! It acts with a role, as a person would, but never manages people or
//! keys. The console shows it once, when it is made, and keeps its SHA-256
//! digest (a token is 32 random bytes, so the digest cannot be worked back)
//! with its role, expiry and last use in `<data dir>/api-keys.json`, owner
//! only. These are not the `ckey_` keys clients connect to the relay with.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, RwLock};

use serde::{Deserialize, Serialize};

use crate::files;
use crate::users::Role;

pub const PREFIX: &str = "clasp_ck_";
/// Keys kept at most.
const MOST: usize = 100;
const FILE: &str = "api-keys.json";
/// A key's last use is written to the file at most this often, in seconds.
const USE_SAVED_EVERY: u64 = 60;

/// One key, as kept and as listed. The token itself is never kept.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ApiKey {
    /// The first 12 hex digits of the digest.
    pub id: String,
    /// What it is for, such as "nightly backup".
    pub label: String,
    pub role: Role,
    pub created_at: u64,
    pub created_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_from: Option<String>,
    /// SHA-256 of the token, hex.
    #[serde(rename = "digest")]
    pub(crate) digest: String,
}

impl ApiKey {
    pub fn live(&self, now: u64) -> bool {
        self.expires_at.is_none_or(|at| at > now)
    }

    /// The name it acts under, in the audit log and on the page.
    pub fn actor(&self) -> String {
        format!("{} (key {})", self.label, self.id)
    }
}

pub struct ApiKeys {
    path: PathBuf,
    keys: RwLock<Vec<ApiKey>>,
    /// One change at a time, held across the file write.
    changing: Mutex<()>,
}

impl ApiKeys {
    /// Open the store in `data_dir`, which must exist.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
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
            changing: Mutex::new(()),
        })
    }

    /// Newest first.
    pub fn list(&self) -> Vec<ApiKey> {
        let mut keys = self.keys.read().unwrap().clone();
        keys.sort_by_key(|k| std::cmp::Reverse(k.created_at));
        keys
    }

    /// Make a key. Returns the token, shown once, and what is kept.
    pub fn mint(
        &self,
        label: &str,
        role: Role,
        expires_at: Option<u64>,
        by: &str,
    ) -> Result<(String, ApiKey), String> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > 80 {
            return Err("Name the key in 1 to 80 characters.".into());
        }
        let now = files::now();
        if expires_at.is_some_and(|at| at <= now) {
            return Err("The expiry is in the past.".into());
        }
        let token = format!("{PREFIX}{}", crate::secret::token());
        let digest = crate::secret::hex(token.as_bytes());
        let key = ApiKey {
            id: digest[..12].to_string(),
            label: label.to_string(),
            role,
            created_at: now,
            created_by: by.to_string(),
            expires_at,
            last_used_at: None,
            last_used_from: None,
            digest,
        };
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        if next.len() >= MOST {
            return Err(format!("{MOST} keys are kept already. Revoke one first."));
        }
        next.push(key.clone());
        self.save(&next)?;
        *self.keys.write().unwrap() = next;
        Ok((token, key))
    }

    /// Stop a key working and drop it. Returns it as it was.
    pub fn revoke(&self, id: &str) -> Result<ApiKey, String> {
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let at = next
            .iter()
            .position(|k| k.id == id)
            .ok_or("There is no such key.")?;
        let key = next.remove(at);
        self.save(&next)?;
        *self.keys.write().unwrap() = next;
        Ok(key)
    }

    /// Drop every key `person` made, as when they are removed. Returns
    /// the keys dropped.
    pub fn revoke_made_by(&self, person: &str) -> Vec<ApiKey> {
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let (gone, kept): (Vec<_>, Vec<_>) = next.drain(..).partition(|k| k.created_by == person);
        if gone.is_empty() {
            return gone;
        }
        if let Err(e) = self.save(&kept) {
            tracing::error!("Console API keys of {person} not revoked: {e}");
            return Vec::new();
        }
        *self.keys.write().unwrap() = kept;
        gone
    }

    /// The keys `person` made are theirs under `name` now, so they still
    /// go when that person is removed.
    pub fn rename_maker(&self, person: &str, name: &str) -> Result<(), String> {
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let mut any = false;
        for key in next.iter_mut().filter(|k| k.created_by == person) {
            key.created_by = name.to_string();
            any = true;
        }
        if any {
            self.save(&next)?;
            *self.keys.write().unwrap() = next;
        }
        Ok(())
    }

    /// The live key a token is, if it is one.
    pub fn find(&self, token: &str, now: u64) -> Option<ApiKey> {
        if !token.starts_with(PREFIX) {
            return None;
        }
        let digest = crate::secret::hex(token.as_bytes());
        self.keys
            .read()
            .unwrap()
            .iter()
            .find(|k| k.digest == digest && k.live(now))
            .cloned()
    }

    /// Whether the key `id` is still there and live.
    pub fn live(&self, id: &str, now: u64) -> bool {
        self.keys
            .read()
            .unwrap()
            .iter()
            .any(|k| k.id == id && k.live(now))
    }

    /// Note a use. Written to the file when the last one written is a
    /// minute old or more, or came from elsewhere.
    pub fn used(&self, id: &str, from: &str, now: u64) {
        let _one = self.change();
        let mut next = self.keys.read().unwrap().clone();
        let Some(key) = next.iter_mut().find(|k| k.id == id) else {
            return;
        };
        let fresh = key
            .last_used_at
            .is_some_and(|at| now < at + USE_SAVED_EVERY)
            && key.last_used_from.as_deref() == Some(from);
        if fresh {
            return;
        }
        key.last_used_at = Some(now);
        key.last_used_from = Some(from.to_string());
        if let Err(e) = self.save(&next) {
            tracing::warn!("Console API key use not saved: {e}");
            return;
        }
        *self.keys.write().unwrap() = next;
    }

    fn save(&self, keys: &[ApiKey]) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(keys).map_err(|e| e.to_string())?;
        files::write_private(&self.path, &bytes)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn change(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The token in `Authorization: Bearer clasp_ck_...`, if the request has one.
pub(crate) fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && token.starts_with(PREFIX)).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> (ApiKeys, PathBuf) {
        let dir = std::env::temp_dir().join(format!("clasp-api-keys-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        files::private_dir(&dir).unwrap();
        (ApiKeys::open(&dir).unwrap(), dir)
    }

    #[test]
    fn a_key_is_found_by_its_token_until_revoked_or_expired() {
        let (keys, dir) = store("find");
        let now = files::now();
        let (token, key) = keys.mint("backup", Role::Viewer, None, "ana").unwrap();
        assert!(token.starts_with(PREFIX));
        assert_eq!(keys.find(&token, now).unwrap().id, key.id);
        assert!(keys.find("clasp_ck_nope", now).is_none());
        assert!(
            keys.find(&key.digest, now).is_none(),
            "the digest is not the key"
        );

        let (soon, _) = keys
            .mint("soon", Role::Operator, Some(now + 10), "ana")
            .unwrap();
        assert!(keys.find(&soon, now).is_some());
        assert!(keys.find(&soon, now + 10).is_none());
        assert!(keys
            .mint("late", Role::Viewer, Some(now - 1), "ana")
            .is_err());
        assert!(keys.mint(" ", Role::Viewer, None, "ana").is_err());

        let reopened = ApiKeys::open(&dir).unwrap();
        assert_eq!(reopened.list().len(), 2);
        let (bens, _) = reopened.mint("ben's", Role::Admin, None, "ben").unwrap();
        assert_eq!(reopened.revoke_made_by("ben").len(), 1);
        assert!(reopened.find(&bens, now).is_none());
        assert_eq!(reopened.list().len(), 2);
        reopened.revoke(&key.id).unwrap();
        assert!(reopened.find(&token, now).is_none());
        assert!(!reopened.live(&key.id, now));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn use_is_written_at_most_once_a_minute_from_one_place() {
        let (keys, dir) = store("use");
        let (_, key) = keys.mint("ci", Role::Viewer, None, "ana").unwrap();
        keys.used(&key.id, "10.0.0.1", 1000);
        keys.used(&key.id, "10.0.0.1", 1030);
        let kept = ApiKeys::open(&dir).unwrap().list()[0].clone();
        assert_eq!(kept.last_used_at, Some(1000));
        keys.used(&key.id, "10.0.0.2", 1031);
        assert_eq!(keys.list()[0].last_used_from.as_deref(), Some("10.0.0.2"));
        keys.used(&key.id, "10.0.0.2", 1100);
        assert_eq!(
            ApiKeys::open(&dir).unwrap().list()[0].last_used_at,
            Some(1100)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_bearer_console_key_is_taken() {
        let mut headers = axum::http::HeaderMap::new();
        assert!(bearer(&headers).is_none());
        headers.insert("authorization", "Bearer ckey_abc".parse().unwrap());
        assert!(bearer(&headers).is_none());
        headers.insert("authorization", "bearer clasp_ck_abc".parse().unwrap());
        assert_eq!(bearer(&headers), Some("clasp_ck_abc"));
        headers.insert("authorization", "Basic clasp_ck_abc".parse().unwrap());
        assert!(bearer(&headers).is_none());
    }
}
