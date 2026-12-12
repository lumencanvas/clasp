//! The Bridge app starts this binary with the flags built by
//! `apps/bridge/electron/ipc/router-args.js`. Every one of them must be
//! known here: clap refuses an unknown flag before it reaches `--help`.

use std::process::Command;

#[test]
fn every_flag_the_bridge_app_passes_is_accepted() {
    let out = Command::new(env!("CARGO_BIN_EXE_clasp-router"))
        .args([
            "--listen",
            "127.0.0.1:7330",
            "--name",
            "CLASP Bridge Server",
            "--announce",
            "--max-sessions",
            "500",
            "--auth-mode",
            "authenticated",
            "--token-file",
            "tokens.txt",
            "--token",
            "cpsk_x",
            "--help",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn an_unknown_flag_is_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_clasp-router"))
        .args(["--health", "--help"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
