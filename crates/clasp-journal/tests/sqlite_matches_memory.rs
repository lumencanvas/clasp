//! The SQLite journal returns what the memory journal returns for every
//! pattern: the same entries in the same order, with or without a limit.
//! The memory journal filters each entry with glob_match, so it is the
//! reference. Addresses include the ones SQL LIKE confused: other case,
//! `_` and `%` that LIKE reads as wildcards, and deeper paths.
#![cfg(feature = "sqlite")]

use clasp_core::Value;
use clasp_journal::{Journal, JournalEntry, MemoryJournal, SqliteJournal};

const ADDRESSES: &[&str] = &[
    "/public/a",
    "/public/a/b",
    "/public/x/secret/deep",
    "/PUBLIC/secret",
    "/Public/a",
    "/public",
    "/public/",
    "/publicx/a",
    "/public0/a",
    "/team_a/x",
    "/teamXa/secret",
    "/team%a/x",
    "/teamxyza/secret",
    "/rooms/r1/x/a",
    "/rooms/r1/secret/x/deep",
    "/rooms/%/x/a",
    "/rooms/alice/public",
    "/rooms/alice/secret/public",
    "/caf\u{e9}/a",
    "/caf\u{e9}/a/b",
    "/a",
    "/b/c",
];

const PATTERNS: &[&str] = &[
    "/public/**",
    "/public/*",
    "/public/a",
    "/PUBLIC/**",
    "/team_a/**",
    "/team%a/**",
    "/team_a/*",
    "/rooms/%/x/**",
    "/rooms/*/x/**",
    "/rooms/*/public",
    "/rooms/**/public",
    "/public/x**",
    "/public/a*",
    "/caf\u{e9}/*",
    "/caf\u{e9}/**",
    "/*",
    "/**",
    "/p?blic/**",
    "/nothing/**",
];

#[tokio::test]
async fn sqlite_returns_what_memory_returns() {
    let memory = MemoryJournal::new(1000);
    let sqlite = SqliteJournal::in_memory().unwrap();
    for (i, address) in ADDRESSES.iter().enumerate() {
        let entry = |_: ()| {
            JournalEntry::from_set(
                address.to_string(),
                Value::Int(i as i64),
                1,
                "author".to_string(),
                1_000 + i as u64,
            )
        };
        memory.append(entry(())).await.unwrap();
        sqlite.append(entry(())).await.unwrap();
    }

    for pattern in PATTERNS {
        for limit in [None, Some(0), Some(1), Some(2), Some(100)] {
            let addresses = |entries: Vec<JournalEntry>| -> Vec<String> {
                entries.into_iter().map(|e| e.address).collect()
            };
            let want = addresses(memory.query(pattern, None, None, limit, &[]).await.unwrap());
            let got = addresses(sqlite.query(pattern, None, None, limit, &[]).await.unwrap());
            assert_eq!(got, want, "pattern {pattern}, limit {limit:?}");
        }
    }
}
