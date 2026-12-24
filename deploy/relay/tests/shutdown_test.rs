//! Graceful shutdown of the real relay binary.
//!
//! These tests start `clasp-relay` as a child process, so they cover the
//! signal handling in `server::run` that an in-process test cannot reach.

#![cfg(unix)]

mod common;

use clasp_client::Clasp;
use common::RelayProcess;
use std::time::Duration;

/// The drain timeout the relays here run with. A shutdown that sleeps the
/// whole timeout (the old behavior) cannot pass the `PROMPT` bound below.
const DRAIN_TIMEOUT_SECS: &str = "30";

/// Upper bound for a shutdown that has nothing, or one session, to drain.
const PROMPT: Duration = Duration::from_secs(5);

#[test]
fn sigterm_exits_promptly_when_idle() {
    let mut relay = RelayProcess::start(&["--drain-timeout", DRAIN_TIMEOUT_SECS]);

    relay.sigterm();
    let (status, took) = relay
        .wait_for_exit(PROMPT)
        .unwrap_or_else(|| panic!("relay still running {PROMPT:?} after SIGTERM"));

    assert_eq!(status.code(), Some(0), "log:\n{}", relay.log());
    let log = relay.log();
    assert!(log.contains("Shutdown complete"), "log:\n{log}");
    eprintln!("idle relay exited {took:?} after SIGTERM");
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_closes_sessions_and_exits_promptly() {
    let mut relay = RelayProcess::start(&["--drain-timeout", DRAIN_TIMEOUT_SECS]);

    let client = Clasp::builder(&relay.url())
        .name("shutdown-test")
        .reconnect(false)
        .connect()
        .await
        .expect("connect");
    client.set("/shutdown/probe", 1i64).await.expect("set");
    assert!(client.is_connected());

    relay.sigterm();
    let (status, took) = relay
        .wait_for_exit(PROMPT)
        .unwrap_or_else(|| panic!("relay still running {PROMPT:?} after SIGTERM"));
    assert_eq!(status.code(), Some(0), "log:\n{}", relay.log());

    // The router tore the session down itself: the relay reports it drained,
    // and it did not run into the timeout.
    let log = relay.log();
    assert!(log.contains("Closing 1 session(s)"), "log:\n{log}");
    assert!(log.contains("Drained 1 session(s)"), "log:\n{log}");
    assert!(!log.contains("Drain timeout"), "log:\n{log}");

    // The client observes the connection going away.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while client.is_connected() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!client.is_connected(), "client still thinks it is connected");
    eprintln!("relay with one session exited {took:?} after SIGTERM");
}
