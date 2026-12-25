//! Passwords: what the console accepts, and how it stores them.
//!
//! Stored as Argon2id with the parameters OWASP gives (19 MiB, two passes,
//! one lane), which are the `argon2` crate's defaults. A hash made with
//! other parameters is replaced at the next successful sign-in.

use argon2::password_hash::{rand_core::OsRng, PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};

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

/// The stored form of `password`.
pub fn hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|e| format!("could not hash the password: {e}"))
}

/// Whether `password` matches `stored`.
pub fn verify(password: &str, stored: &str) -> bool {
    if password.len() > MAX_LEN * 4 {
        return false;
    }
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
    DECOY.get_or_init(|| hash("decoy password that matches nothing").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verify_and_use_current_parameters() {
        let stored = hash("correct horse battery staple").unwrap();
        assert!(stored.starts_with("$argon2id$"));
        assert!(verify("correct horse battery staple", &stored));
        assert!(!verify("correct horse battery stapler", &stored));
        assert!(!needs_rehash(&stored));
        assert!(needs_rehash("not a hash"));
        assert!(!verify("anything", "not a hash"));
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
        assert!(verify("correct horse battery staple", &stored));
        assert!(needs_rehash(&stored));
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
