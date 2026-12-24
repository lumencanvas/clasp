//! Options that cannot work stop the relay at startup, and a damaged
//! snapshot is kept instead of overwritten. Options a 4.5 relay took start
//! with a warning (`legacy_startup_test.rs`).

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

#[test]
fn mqtt_tls_without_certificates_is_refused() {
    let log = refused(&["--mqtt-port", &free_port().to_string(), "--mqtt-tls"]);
    assert!(log.contains("--mqtt-tls needs --cert and --key"), "{log}");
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
