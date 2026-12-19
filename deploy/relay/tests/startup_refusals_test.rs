//! Options that would silently do nothing stop the relay at startup, and a
//! damaged snapshot is kept instead of overwritten.

mod common;

use common::{free_port, RelayProcess};
use std::time::Duration;

/// The log of a relay that must refuse to start with `args`.
fn refused(args: &[&str]) -> String {
    let mut relay = RelayProcess::spawn(args);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running with {args:?}:\n{}", relay.log()));
    assert!(!status.success());
    relay.log()
}

#[cfg(not(feature = "caps"))]
#[test]
fn a_trust_anchor_without_the_caps_feature_is_refused() {
    let log = refused(&["--trust-anchor", "root.pub"]);
    assert!(log.contains("--trust-anchor"), "{log}");
    assert!(log.contains("--features caps"), "{log}");
}

#[cfg(all(feature = "caps", feature = "registry"))]
#[test]
fn token_options_on_an_open_relay_are_refused() {
    for (flag, file) in [("--trust-anchor", "root.pub"), ("--registry-db", "e.db")] {
        let log = refused(&[flag, file]);
        assert!(log.contains(&format!("{flag} needs --auth-port")), "{log}");
    }
}

#[cfg(not(any(feature = "journal", feature = "rules")))]
#[test]
fn every_unbuilt_feature_is_named() {
    let log = refused(&["--journal", "j.db", "--rules", "r.json"]);
    assert!(log.contains("--features journal,rules"), "{log}");
}

#[test]
fn certificates_nothing_uses_are_refused() {
    let log = refused(&["--cert", "c.pem", "--key", "k.pem"]);
    assert!(log.contains("--ws-tls"), "{log}");
}

#[test]
fn a_zero_persist_interval_is_refused() {
    let log = refused(&["--persist", "s.json", "--persist-interval", "0"]);
    assert!(log.contains("--persist-interval"), "{log}");
}

#[test]
fn an_admin_token_file_without_a_clasp_token_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("admin-token");
    std::fs::write(&token, "0123456789abcdef").unwrap();
    let log = refused(&[
        "--auth-port",
        &free_port().to_string(),
        "--auth-db",
        dir.path().join("auth.db").to_str().unwrap(),
        "--no-guest",
        "--no-register",
        "--admin-token",
        token.to_str().unwrap(),
    ]);
    assert!(log.contains("does not hold a CLASP token"), "{log}");
    assert!(!log.contains("0123456789abcdef"), "the log shows the file");
}

#[test]
fn a_damaged_snapshot_is_set_aside() {
    let damaged = r#"{"params":[{"address":"/a","#;
    let relay = RelayProcess::start_with(
        &["--persist", "state.json", "--persist-interval", "1"],
        |dir| std::fs::write(dir.join("state.json"), damaged).unwrap(),
    );
    relay.log_with("does not parse");
    let aside = std::fs::read_dir(relay.dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains("state.json.corrupt-"))
        .unwrap_or_else(|| panic!("no file set aside:\n{}", relay.log()));
    assert_eq!(std::fs::read_to_string(aside).unwrap(), damaged);
}
