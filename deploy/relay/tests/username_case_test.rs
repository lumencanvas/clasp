//! Usernames are unique whatever their case: `Alice` cannot register next
//! to `alice`, so one user cannot pass for another.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use clasp_core::security::CpskValidator;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState};

fn app() -> axum::Router {
    let state = AuthState::new(
        ":memory:",
        Arc::new(CpskValidator::new()),
        Some(vec!["read:/**".to_string()]),
        Default::default(),
    )
    .unwrap();
    auth_router(Arc::new(state), None)
}

async fn post(app: &axum::Router, uri: &str, from: &str, username: &str) -> StatusCode {
    let body = json!({ "username": username, "password": "right-password" });
    let mut req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let peer: SocketAddr = from.parse().unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn a_username_differing_only_in_case_is_taken() {
    let app = app();
    assert_eq!(
        post(&app, "/auth/register", "192.0.2.1:1000", "alice").await,
        StatusCode::OK
    );
    for other in ["Alice", "ALICE", " alice "] {
        assert_eq!(
            post(&app, "/auth/register", "192.0.2.2:1000", other).await,
            StatusCode::CONFLICT,
            "{other}"
        );
    }
    assert_eq!(
        post(&app, "/auth/login", "192.0.2.3:1000", "alice").await,
        StatusCode::OK
    );
}
