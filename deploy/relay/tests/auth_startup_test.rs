//! What the auth server will start with. Its guest and register endpoints
//! hand a token to anyone, so they need the scope templates of an app
//! config; without one the relay refuses to start unless both are turned
//! off. The app config comes only from `--app-config`.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clasp_core::security::{CpskValidator, TokenValidator, ValidationResult};
use common::{free_port, RelayProcess};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState};

#[test]
fn auth_without_an_app_config_does_not_start() {
    let dir = tempfile::tempdir().unwrap();
    let auth_db = dir.path().join("auth.db");
    let mut relay = RelayProcess::spawn(&[
        "--auth-port",
        &free_port().to_string(),
        "--auth-db",
        auth_db.to_str().unwrap(),
    ]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(relay.log().contains("--app-config"), "{}", relay.log());
}

#[test]
fn auth_without_guest_and_register_starts_without_an_app_config() {
    let dir = tempfile::tempdir().unwrap();
    let auth_db = dir.path().join("auth.db");
    let auth_port = free_port();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port.to_string(),
        "--auth-db",
        auth_db.to_str().unwrap(),
        "--no-guest",
        "--no-register",
    ]);
    let status = |path: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", auth_port))
            .unwrap_or_else(|e| panic!("auth port: {e}\n{}", relay.log()));
        let body = r#"{"username":"someone","password":"password1"}"#;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        use std::io::{Read, Write};
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response.split(' ').nth(1).unwrap_or("").to_string()
    };
    // The auth port may take a moment after the WebSocket port.
    let mut tries = 0;
    while std::net::TcpStream::connect(("127.0.0.1", auth_port)).is_err() && tries < 200 {
        std::thread::sleep(Duration::from_millis(25));
        tries += 1;
    }
    assert_eq!(status("/auth/guest"), "404");
    assert_eq!(status("/auth/register"), "404");
    assert_eq!(status("/auth/login"), "401");
}

#[test]
fn an_app_config_is_not_picked_up_from_the_working_directory() {
    // A file in ./config that is not an app config: a relay that still
    // looked there would fail to parse it and exit.
    let relay = RelayProcess::start_with(&[], |dir| {
        std::fs::create_dir(dir.join("config")).unwrap();
        std::fs::write(dir.join("config").join("app.json"), "not json").unwrap();
    });
    assert!(!relay.log().contains("app config"), "{}", relay.log());
}

#[tokio::test]
async fn tokens_without_scope_templates_grant_nothing() {
    let validator = Arc::new(CpskValidator::new());
    let state =
        AuthState::new(":memory:", Arc::clone(&validator), None, Default::default()).unwrap();
    let app = auth_router(Arc::new(state), None);
    let req = Request::builder()
        .method("POST")
        .uri("/auth/guest")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    match validator.validate(body["token"].as_str().unwrap()) {
        ValidationResult::Valid(info) => assert!(info.scopes.is_empty(), "{:?}", info.scopes),
        _ => panic!("token not valid"),
    }
}

#[test]
fn a_token_ttl_of_zero_does_not_start() {
    let dir = tempfile::tempdir().unwrap();
    let auth_db = dir.path().join("auth.db");
    let mut relay = RelayProcess::spawn(&[
        "--auth-port",
        &free_port().to_string(),
        "--auth-db",
        auth_db.to_str().unwrap(),
        "--no-guest",
        "--no-register",
        "--token-ttl",
        "0",
    ]);
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(20))
        .unwrap_or_else(|| panic!("relay kept running:\n{}", relay.log()));
    assert!(!status.success());
    assert!(relay.log().contains("--token-ttl"), "{}", relay.log());
}
