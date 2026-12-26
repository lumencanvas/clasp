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
}
