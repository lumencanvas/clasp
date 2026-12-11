//! Guest identities, each bound to a secret the relay issues once.
//!
//! A guest id is public: it shows in presence and in the addresses a guest
//! writes. So the relay never lets a client name an id it did not issue,
//! and an issued id comes back only with the `guest_secret` that was
//! returned with it. Only a SHA-256 of the secret is stored.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

/// Guests not seen for this long are forgotten, and their ids with them.
pub(super) const GUEST_RETENTION_SECS: i64 = 90 * 24 * 3600;

pub(super) fn create_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS guests (
            id TEXT PRIMARY KEY,
            secret_hash TEXT NOT NULL,
            last_seen INTEGER NOT NULL
        );",
    )
}

/// Record a new guest `id` and return its secret.
pub(super) fn create(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<String> {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let secret = hex(&bytes);
    conn.execute(
        "DELETE FROM guests WHERE last_seen < ?1",
        [now - GUEST_RETENTION_SECS],
    )?;
    conn.execute(
        "INSERT INTO guests (id, secret_hash, last_seen) VALUES (?1, ?2, ?3)",
        (id, digest(&secret), now),
    )?;
    Ok(secret)
}

/// Whether `secret` is the one issued with guest `id`. False for an id
/// that was never issued, so the answer does not say which ids exist.
pub(super) fn verify(conn: &Connection, id: &str, secret: Option<&str>) -> rusqlite::Result<bool> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT secret_hash FROM guests WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let given = digest(secret.unwrap_or(""));
    Ok(match stored {
        Some(stored) => constant_time_eq(stored.as_bytes(), given.as_bytes()),
        None => false,
    })
}

pub(super) fn touch(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE guests SET last_seen = ?2 WHERE id = ?1", (id, now))?;
    Ok(())
}

/// Forget guest `id`, once it belongs to a registered user.
pub(super) fn remove(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM guests WHERE id = ?1", [id])?;
    Ok(())
}

fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
