//! Password hashing off the async runtime.
//!
//! Argon2 takes a large fraction of a second by design. It runs on the
//! blocking pool, at most `max_parallel` at a time, so a burst of logins
//! neither stalls the runtime's workers nor takes every core.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Semaphore;

/// How long a request waits for a hashing slot before it is refused.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub(super) enum HashError {
    /// Every slot stayed busy for `QUEUE_TIMEOUT`.
    Busy,
    Failed,
}

pub(super) struct Passwords {
    slots: Arc<Semaphore>,
    /// The hash a missing user's login is checked against, so it costs the
    /// same as a wrong password.
    dummy: Arc<OnceLock<String>>,
}

impl Passwords {
    pub(super) fn new(max_parallel: usize) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(max_parallel.max(1))),
            dummy: Arc::new(OnceLock::new()),
        }
    }

    pub(super) async fn hash(&self, password: String) -> Result<String, HashError> {
        self.run(move || hash(&password).ok_or(HashError::Failed))
            .await
    }

    /// Whether `password` matches `stored`. With no stored hash (no such
    /// user) the password is checked against a dummy hash and the answer is
    /// false.
    pub(super) async fn verify(
        &self,
        password: String,
        stored: Option<String>,
    ) -> Result<bool, HashError> {
        let dummy = Arc::clone(&self.dummy);
        self.run(move || {
            let (hash, real) = match &stored {
                Some(stored) => (stored.as_str(), true),
                None => (
                    dummy
                        .get_or_init(|| hash("no such user").unwrap_or_default())
                        .as_str(),
                    false,
                ),
            };
            let parsed = PasswordHash::new(hash).map_err(|_| HashError::Failed)?;
            let matches = Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok();
            Ok(real && matches)
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, HashError> + Send + 'static,
    ) -> Result<T, HashError> {
        let permit = tokio::time::timeout(QUEUE_TIMEOUT, Arc::clone(&self.slots).acquire_owned())
            .await
            .map_err(|_| HashError::Busy)?
            .map_err(|_| HashError::Failed)?;
        tokio::task::spawn_blocking(move || {
            let result = work();
            drop(permit);
            result
        })
        .await
        .map_err(|_| HashError::Failed)?
    }
}

fn hash(password: &str) -> Option<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .ok()
        .map(|h| h.to_string())
}
