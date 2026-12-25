//! Passwords: what the console accepts, and how it stores them.
//!
//! Stored as Argon2id with the parameters OWASP gives (19 MiB, two passes,
//! one lane), which are the `argon2` crate's defaults. A hash made with
//! other parameters is replaced at the next successful sign-in.

use argon2::password_hash::{rand_core::OsRng, PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use std::sync::{Condvar, Mutex, OnceLock};

/// Shortest password accepted: NIST SP 800-63B for a password that is the
/// only factor.
pub const MIN_LEN: usize = 15;
/// Longest password accepted, which bounds the hashing work per request.
pub const MAX_LEN: usize = 128;

/// Passwords long enough to pass the length rule that are still among the
/// first tried.
const BLOCKED: &[&str] = &[
    "123456789012345",
    "1234567890123456",
    "password1234567",
    "passwordpassword",
    "qwertyuiopasdfg",
    "qwertyuiopasdfgh",
    "adminadminadmin",
    "letmeinletmein1",
    "iloveyouiloveyou",
    "changemechangeme",
];

/// Why a password is not accepted, in words for the person choosing it.
pub fn problem(password: &str, user: &str) -> Option<String> {
    let len = password.chars().count();
    if len < MIN_LEN {
        return Some(format!(
            "Use at least {MIN_LEN} characters. A few unrelated words is easy to remember."
        ));
    }
    if len > MAX_LEN {
        return Some(format!("Use at most {MAX_LEN} characters."));
    }
    let lower = password.to_lowercase();
    if !user.is_empty() && lower.contains(&user.to_lowercase()) {
        return Some("Leave your name out of your password.".to_string());
    }
    if BLOCKED.contains(&lower.as_str()) || lower.chars().all(|c| lower.starts_with(c)) {
        return Some("That password is among the first anyone would try.".to_string());
    }
    for word in ["clasp", "console"] {
        if lower.starts_with(word) && lower[word.len()..].chars().all(|c| c.is_ascii_digit()) {
            return Some("That password is among the first anyone would try.".to_string());
        }
    }
    None
}

/// Most Argon2 runs at once, across the console. Each run takes 19 MiB
/// and tens of milliseconds, so a burst of sign-ins must not take the
/// memory or the blocking threads of the program the console runs in.
const AT_ONCE: usize = 2;
/// Most sign-ins waiting for a turn. Past this a sign-in is refused as
/// busy, before any work is done.
const QUEUE: usize = 16;

/// The console is checking as many passwords as it will at once.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy;

#[derive(Default)]
struct Gate {
    counts: Mutex<(usize, usize)>,
    turn: Condvar,
}

struct Permit(&'static Gate);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.counts.lock().unwrap().0 -= 1;
        self.0.turn.notify_one();
    }
}

impl Gate {
    /// Wait for a turn. With `bounded`, `None` when the queue is full.
    fn enter(&'static self, bounded: bool) -> Option<Permit> {
        let mut counts = self.counts.lock().unwrap();
        if counts.0 >= AT_ONCE {
            if bounded && counts.1 >= QUEUE {
                return None;
            }
            counts.1 += 1;
            while counts.0 >= AT_ONCE {
                counts = self.turn.wait(counts).unwrap();
            }
            counts.1 -= 1;
        }
        counts.0 += 1;
        Some(Permit(self))
    }
}

/// Wait for a turn to run Argon2. With `bounded`, `None` when the queue
/// is full.
fn permit(bounded: bool) -> Option<Permit> {
    static GATE: OnceLock<Gate> = OnceLock::new();
    GATE.get_or_init(Gate::default).enter(bounded)
}

/// The stored form of `password`. Waits its turn: see [`AT_ONCE`].
pub fn hash(password: &str) -> Result<String, String> {
    let _turn = permit(false);
    hash_now(password)
}

fn hash_now(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| format!("could not hash the password: {e}"))
}

/// Whether `password` matches `stored`, or [`Busy`] when too many
/// checks are already waiting.
pub fn verify(password: &str, stored: &str) -> Result<bool, Busy> {
    if password.len() > MAX_LEN * 4 {
        return Ok(false);
    }
    let _turn = permit(true).ok_or(Busy)?;
    Ok(verify_now(password, stored))
}

fn verify_now(password: &str, stored: &str) -> bool {
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// Whether `stored` was made with other parameters than [`hash`] uses
/// now, so it should be replaced.
pub fn needs_rehash(stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return true;
    };
    let current = argon2::Params::default();
    let param = |name: &str| parsed.params.get_decimal(name);
    parsed.algorithm.as_str() != "argon2id"
        || param("m") != Some(current.m_cost())
        || param("t") != Some(current.t_cost())
        || param("p") != Some(current.p_cost())
}

/// A hash to verify against when the user does not exist, so a sign-in
/// for an unknown name takes as long as one for a known name.
pub fn decoy() -> &'static str {
    static DECOY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DECOY.get_or_init(|| hash_now("decoy password that matches nothing").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verify_and_use_current_parameters() {
        let stored = hash("correct horse battery staple").unwrap();
        assert!(stored.starts_with("$argon2id$"));
        assert_eq!(verify("correct horse battery staple", &stored), Ok(true));
        assert_eq!(verify("correct horse battery stapler", &stored), Ok(false));
        assert!(!needs_rehash(&stored));
        assert!(needs_rehash("not a hash"));
        assert_eq!(verify("anything", "not a hash"), Ok(false));
    }

    #[test]
    fn a_hash_with_old_parameters_is_replaced() {
        let weak = Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            argon2::Params::new(4096, 1, 1, None).unwrap(),
        );
        let salt = SaltString::generate(&mut OsRng);
        let stored = weak
            .hash_password(b"correct horse battery staple", &salt)
            .unwrap()
            .to_string();
        assert_eq!(verify("correct horse battery staple", &stored), Ok(true));
        assert!(needs_rehash(&stored));
    }

    #[test]
    fn a_burst_runs_a_few_at_a_time_and_refuses_past_the_queue() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        // A gate of its own, so tests checking passwords meanwhile are not
        // turned away by this burst.
        let gate: &'static Gate = Box::leak(Box::default());
        let (running, most, busy) = (
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        );
        std::thread::scope(|scope| {
            for _ in 0..(AT_ONCE + QUEUE + 8) {
                scope.spawn(|| match gate.enter(true) {
                    Some(_turn) => {
                        most.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(40));
                        running.fetch_sub(1, SeqCst);
                    }
                    None => {
                        busy.fetch_add(1, SeqCst);
                    }
                });
            }
        });
        assert!(most.into_inner() <= AT_ONCE);
        assert!(busy.into_inner() > 0, "past the queue, a check is refused");
        assert_eq!(*gate.counts.lock().unwrap(), (0, 0));
    }

    #[test]
    fn the_policy_explains_what_is_wrong() {
        assert!(problem("short", "ana").unwrap().contains("15"));
        assert!(problem(&"x".repeat(129), "ana").is_some());
        assert!(problem("ana-is-my-name-today", "ana").is_some());
        assert!(problem("passwordpassword", "ana").is_some());
        assert!(problem("aaaaaaaaaaaaaaaaaaaa", "ana").is_some());
        assert!(problem("clasp123456789012", "ana").is_some());
        assert!(problem("violet ferry lamp orbit", "ana").is_none());
    }
}
