//! The first admin, without a default password anyone could look up.
//!
//! While no admin can sign in, the console holds a pending account and a
//! one-time setup link: a 32-byte token, printed at start and written to
//! `setup-token` in the data directory, owner-only. Whoever opens the link
//! within 30 minutes chooses the admin's name and password; the token
//! then stops working and the file is removed. A restart while setup is
//! still pending makes a new token. Every request that works before setup
//! needs the token, so a console nobody has set up cannot be taken over by
//! the first person to find it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{files, secret};

/// How long a setup link works.
pub const SETUP_TTL: Duration = Duration::from_secs(30 * 60);

/// The pending setup token, if there is one.
pub struct Setup {
    path: PathBuf,
    kept: Mutex<Option<([u8; 32], Instant)>>,
}

impl Setup {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("setup-token"),
            kept: Mutex::new(None),
        }
    }

    /// Make a new token, replacing any before it, and write it to the
    /// data directory. Returns the token.
    pub fn mint(&self) -> Result<String, String> {
        let token = secret::token();
        let note = format!(
            "{token}\n\nOne-time CLASP Console setup token. It works for 30 minutes, once.\n\
             Open the console and add #{token} to its address, or paste the token when asked.\n"
        );
        files::write_private(&self.path, note.as_bytes())
            .map_err(|e| format!("could not write {}: {e}", self.path.display()))?;
        *self.kept.lock().unwrap() = Some((secret::digest(&token), Instant::now() + SETUP_TTL));
        Ok(token)
    }

    /// Whether `token` is the pending one and still in time.
    pub fn check(&self, token: &str) -> bool {
        match &*self.kept.lock().unwrap() {
            Some((kept, until)) => Instant::now() < *until && secret::matches(token, kept),
            None => false,
        }
    }

    /// Whether a token is waiting to be used.
    pub fn pending(&self) -> bool {
        matches!(&*self.kept.lock().unwrap(), Some((_, until)) if Instant::now() < *until)
    }

    /// Use `token`: true when it was the pending one and in time, and then
    /// it stops working and its file is removed, in one step, so it works
    /// for one request even when two arrive together.
    pub fn take(&self, token: &str) -> bool {
        let mut kept = self.kept.lock().unwrap();
        let good = matches!(&*kept, Some((digest, until)) if Instant::now() < *until && secret::matches(token, digest));
        if good {
            *kept = None;
            let _ = std::fs::remove_file(&self.path);
        }
        good
    }

    /// The token was used: it stops working and its file is removed.
    pub fn finish(&self) {
        *self.kept.lock().unwrap() = None;
        let _ = std::fs::remove_file(&self.path);
    }

    /// Where the token is written.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_works_once_and_its_file_goes() {
        let dir = std::env::temp_dir().join(format!("clasp-console-setup-{}", std::process::id()));
        files::private_dir(&dir).unwrap();
        let setup = Setup::new(&dir);
        assert!(!setup.pending());
        let token = setup.mint().unwrap();
        assert!(setup.pending());
        assert!(std::fs::read_to_string(setup.path())
            .unwrap()
            .starts_with(&token));
        assert!(setup.check(&token));
        assert!(!setup.check("wrong"));
        let newer = setup.mint().unwrap();
        assert!(!setup.check(&token), "a new token replaces the old one");
        assert!(setup.check(&newer));
        assert!(!setup.take("wrong"));
        assert!(setup.take(&newer));
        assert!(!setup.take(&newer), "a token works once");
        assert!(!setup.check(&newer));
        assert!(!setup.path().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
