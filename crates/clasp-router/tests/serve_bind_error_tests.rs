//! `serve_all` returns an error when a listener cannot bind, so a process
//! whose only listener failed does not exit as if it had been stopped.

#![cfg(feature = "websocket")]

use std::time::Duration;

use clasp_router::{MultiProtocolConfig, Router};

#[tokio::test]
async fn serve_all_errors_when_its_port_is_taken() {
    // Another program holds the port.
    let held = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = held.local_addr().unwrap().to_string();

    let config = MultiProtocolConfig {
        websocket_addr: Some(addr),
        ..Default::default()
    };
    let result = tokio::time::timeout(Duration::from_secs(5), Router::default().serve_all(config))
        .await
        .expect("serve_all should end when its only listener fails");
    let err = result.expect_err("a listener that cannot bind is an error");
    // "Address already in use" on Unix, "Only one usage of each socket
    // address" (os error 10048) on Windows.
    let text = err.to_string().to_lowercase();
    assert!(
        text.contains("in use") || text.contains("only one usage") || text.contains("10048"),
        "unexpected error: {err}"
    );
    drop(held);
}
