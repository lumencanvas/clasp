//! --journal-max-entries on the real relay binary: the journal is cut down
//! to the newest entries, and a relay restarted on it still has every param.

#![cfg(all(unix, feature = "journal"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_journal::{Journal, SqliteJournal};
use common::RelayProcess;
use std::time::{Duration, Instant};

async fn connect(relay: &RelayProcess) -> Clasp {
    Clasp::builder(&relay.url())
        .reconnect(false)
        .connect()
        .await
        .expect("connect")
}

#[tokio::test]
async fn the_journal_keeps_the_newest_entries_and_a_restart_restores_every_param() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.db");
    let path = path.to_str().unwrap();
    let args = ["--journal", path, "--journal-max-entries", "5"];

    let mut relay = RelayProcess::start(&args);
    let client = connect(&relay).await;
    client.set("/kept/early", 1).await.unwrap();
    for value in 1..=30 {
        client.set("/kept/n", value).await.unwrap();
    }
    assert_eq!(client.get("/kept/n").await.unwrap(), Value::Int(30));

    // Appends are queued: wait for all 31, then for the relay's check,
    // which runs every 5 seconds.
    let reader = SqliteJournal::new(path).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while reader.latest_seq().await.unwrap() < 31 {
        assert!(Instant::now() < deadline, "the SETs were not all journaled");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    loop {
        let len = reader.len().await.unwrap();
        if len <= 5 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "journal still holds {len} entries"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    client.close().await;
    relay.kill();
    let relay = RelayProcess::start(&args);
    let client = connect(&relay).await;
    assert_eq!(client.get("/kept/n").await.unwrap(), Value::Int(30));
    assert_eq!(client.get("/kept/early").await.unwrap(), Value::Int(1));
}
