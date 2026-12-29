//! Who is signed in. The browser holds a random 32-byte token in an
//! HttpOnly, SameSite=Strict cookie; the console keeps only its hash.
//!
//! A sign-in ends after 30 minutes without a request, after 12 hours in
//! any case, at sign-out, and when the person's password, role or account
//! changes.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::secret;

pub const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
pub const ABSOLUTE_LIMIT: Duration = Duration::from_secs(12 * 60 * 60);

struct Signin {
    user: String,
    started: Instant,
    last: Instant,
}

#[derive(Default)]
pub struct Signins {
    by_digest: Mutex<HashMap<[u8; 32], Signin>>,
}

impl Signins {
    /// Sign `user` in. Returns the token for the cookie.
    pub fn start(&self, user: &str) -> String {
        let token = secret::token();
        let now = Instant::now();
        let mut map = self.by_digest.lock().unwrap();
        map.retain(|_, s| live(s, now));
        map.insert(
            secret::digest(&token),
            Signin {
                user: user.to_string(),
                started: now,
                last: now,
            },
        );
        token
    }

    /// The person `token` signs in, if the sign-in is still live. Counts as
    /// activity.
    pub fn user(&self, token: &str) -> Option<String> {
        let now = Instant::now();
        let mut map = self.by_digest.lock().unwrap();
        let digest = secret::digest(token);
        let signin = map.get_mut(&digest)?;
        if !live(signin, now) {
            map.remove(&digest);
            return None;
        }
        signin.last = now;
        Some(signin.user.clone())
    }

    /// The person `token` signs in, if the sign-in is still live, without
    /// counting as activity.
    pub fn holder(&self, token: &str) -> Option<String> {
        let map = self.by_digest.lock().unwrap();
        let signin = map.get(&secret::digest(token))?;
        live(signin, Instant::now()).then(|| signin.user.clone())
    }

    /// End the sign-in `token` holds.
    pub fn end(&self, token: &str) {
        self.by_digest
            .lock()
            .unwrap()
            .remove(&secret::digest(token));
    }

    /// End every sign-in of `user`, except `keep` (the token of the request
    /// making the change, so changing your own password keeps you signed in).
    pub fn end_user(&self, user: &str, keep: Option<&str>) {
        let keep = keep.map(secret::digest);
        self.by_digest
            .lock()
            .unwrap()
            .retain(|digest, s| s.user != user || Some(*digest) == keep);
    }

    /// Rename every sign-in of `from`.
    pub fn rename(&self, from: &str, to: &str) {
        for signin in self.by_digest.lock().unwrap().values_mut() {
            if signin.user == from {
                signin.user = to.to_string();
            }
        }
    }
}

/// Sign-ins carried across a restart: only digests and ages, read once.
#[derive(serde::Serialize, serde::Deserialize)]
struct Carried {
    written_at: u64,
    signins: Vec<CarriedSignin>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CarriedSignin {
    digest: String,
    user: String,
    /// Seconds since it started and since its last request.
    age: u64,
    idle: u64,
}

/// A carried file older than this is left unread: the restart it was
/// written for did not happen soon after.
const CARRY_LIMIT: u64 = 120;

impl Signins {
    /// Write the live sign-ins to `path`, for the next start to take up
    /// after a restart.
    pub(crate) fn carry(&self, path: &std::path::Path) -> std::io::Result<()> {
        let now = Instant::now();
        let signins = self
            .by_digest
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| live(s, now))
            .map(|(digest, s)| CarriedSignin {
                digest: digest.iter().map(|b| format!("{b:02x}")).collect(),
                user: s.user.clone(),
                age: now.duration_since(s.started).as_secs(),
                idle: now.duration_since(s.last).as_secs(),
            })
            .collect();
        let carried = Carried {
            written_at: crate::files::now(),
            signins,
        };
        let text = serde_json::to_vec(&carried).map_err(std::io::Error::other)?;
        crate::files::write_private(path, &text)
    }

    /// Take up the sign-ins carried in `path`, if it was written moments
    /// ago, and remove it either way.
    pub(crate) fn take_carried(&self, path: &std::path::Path) {
        let Ok(text) = std::fs::read(path) else {
            return;
        };
        let _ = std::fs::remove_file(path);
        let Ok(carried) = serde_json::from_slice::<Carried>(&text) else {
            return;
        };
        if crate::files::now().saturating_sub(carried.written_at) > CARRY_LIMIT {
            return;
        }
        let now = Instant::now();
        let mut map = self.by_digest.lock().unwrap();
        for s in carried.signins {
            let Some(digest) = unhex(&s.digest) else {
                continue;
            };
            let (Some(started), Some(last)) = (
                now.checked_sub(Duration::from_secs(s.age)),
                now.checked_sub(Duration::from_secs(s.idle)),
            ) else {
                continue;
            };
            let signin = Signin {
                user: s.user,
                started,
                last,
            };
            if live(&signin, now) {
                map.insert(digest, signin);
            }
        }
    }
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn live(signin: &Signin, now: Instant) -> bool {
    now.duration_since(signin.last) < IDLE_LIMIT
        && now.duration_since(signin.started) < ABSOLUTE_LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_out_and_end_others() {
        let signins = Signins::default();
        let a = signins.start("ana");
        let b = signins.start("ana");
        let c = signins.start("ben");
        assert_eq!(signins.user(&a).as_deref(), Some("ana"));
        assert_eq!(signins.user("forged"), None);
        signins.end_user("ana", Some(&a));
        assert!(
            signins.user(&a).is_some(),
            "the request's own sign-in stays"
        );
        assert!(signins.user(&b).is_none());
        signins.rename("ben", "benjamin");
        assert_eq!(signins.user(&c).as_deref(), Some("benjamin"));
        signins.end(&a);
        assert!(signins.user(&a).is_none());
    }

    #[test]
    fn sign_ins_carry_across_a_restart_once() {
        let dir = std::env::temp_dir().join(format!("clasp-carry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("signins.carry");
        let before = Signins::default();
        let token = before.start("ana");
        before.carry(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains(&token), "only the digest is written");
        let after = Signins::default();
        after.take_carried(&path);
        assert_eq!(after.user(&token).as_deref(), Some("ana"));
        assert!(!path.exists(), "read once");
        let text = serde_json::to_string(&Carried {
            written_at: crate::files::now() - CARRY_LIMIT - 1,
            signins: vec![],
        })
        .unwrap();
        std::fs::write(&path, text).unwrap();
        Signins::default().take_carried(&path);
        assert!(!path.exists(), "an old file is removed unread");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
