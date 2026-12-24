//! Integration tests for the DefraDB-backed parameter state (feature
//! `defra-state`). The whole file compiles to nothing without the feature.
//!
//! These require a running DefraDB instance and are `#[ignore]` by default;
//! run with `cargo test -p clasp-router --features defra-state -- --ignored`
//! against a DefraDB at `http://localhost:9181`.
#![cfg(feature = "defra-state")]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clasp_core::Value;
use clasp_router::{DefraStateConfig, Router, RouterConfig};

fn unique_addr(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("/defra-state/{tag}/{nanos}")
}

/// A param written through a DefraDB-backed router survives a restart: a fresh
/// router preloads its state from DefraDB and serves the value (scaling plan
/// Phase 2 "restart and reload" gate).
#[tokio::test]
#[ignore = "requires a running DefraDB at http://localhost:9181"]
async fn router_reloads_param_state_after_restart() {
    let url = "http://localhost:9181";
    let addr = unique_addr("restart");
    let writer = "test-writer".to_string();

    // First node: write a param, give the write-back worker time to flush.
    {
        let router = Router::new(RouterConfig::default())
            .with_defra_state(url, DefraStateConfig::default())
            .await
            .expect("connect to DefraDB");
        router
            .state()
            .set(&addr, Value::Int(7), &writer, None, false, false, None)
            .expect("set param");
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Router (and its store) is dropped here, closing the write-back worker.
    }

    // Second node: a fresh router preloads from DefraDB and sees the param.
    let restarted = Router::new(RouterConfig::default())
        .with_defra_state(url, DefraStateConfig::default())
        .await
        .expect("reconnect to DefraDB");
    assert_eq!(restarted.state().get(&addr), Some(Value::Int(7)));
}
