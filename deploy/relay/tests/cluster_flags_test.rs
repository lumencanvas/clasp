//! Startup behavior of the cluster flags on the real relay binary.

mod common;

use common::RelayProcess;
use std::time::Duration;

#[test]
fn single_node_startup_reports_no_bus() {
    let relay = RelayProcess::start(&[]);
    let log = relay.log_with("Signal bus: in-process");

    assert!(log.contains("Pod id: relay-"), "log:\n{log}");
    assert!(log.contains("Signal bus: in-process"), "log:\n{log}");
    assert!(!log.contains("NATS at"), "log:\n{log}");
}

#[test]
fn pod_id_flag_gets_a_boot_suffix() {
    let relay = RelayProcess::start(&["--pod-id", "clasp-relay-0"]);
    let log = relay.log_with("Pod id: ");

    let id = log
        .lines()
        .find_map(|line| line.split("Pod id: ").nth(1))
        .unwrap_or_else(|| panic!("no pod id in log:\n{log}"))
        .trim();
    let suffix = id
        .strip_prefix("clasp-relay-0-")
        .unwrap_or_else(|| panic!("pod id {id:?} does not start with the given name"));
    assert_eq!(suffix.len(), 8, "pod id {id:?}");
}

/// A build without the `nats` feature must refuse `--nats-url` and say which
/// feature is missing, not start as a silent single node.
#[cfg(not(feature = "nats"))]
#[test]
fn nats_url_without_the_feature_fails_at_startup() {
    let mut relay = RelayProcess::spawn(&["--nats-url", "nats://127.0.0.1:1"]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(10))
        .expect("relay should exit at startup");
    assert_ne!(status.code(), Some(0));
    let log = relay.log();
    assert!(log.contains("--features nats"), "log:\n{log}");
}

/// NATS auth options without a NATS URL are a configuration mistake.
#[test]
fn nats_options_without_a_url_fail_at_startup() {
    let mut relay = RelayProcess::spawn(&["--nats-token", "t"]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(10))
        .expect("relay should exit at startup");
    assert_ne!(status.code(), Some(0));
    let log = relay.log();
    assert!(log.contains("--nats-url"), "log:\n{log}");
}
