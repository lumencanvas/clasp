//! `--cors-origin` for the auth API: a list allows only its origins, and
//! `*` (alone or in the list) allows any origin. `*` used to panic at
//! startup inside tower-http.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clasp_core::security::CpskValidator;
use std::sync::Arc;
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState};

fn app(origins: &str) -> axum::Router {
    let state = AuthState::new(
        ":memory:",
        Arc::new(CpskValidator::new()),
        Some(vec!["read:/**".to_string()]),
        Default::default(),
    )
    .unwrap();
    auth_router(Arc::new(state), Some(origins))
}

/// The Access-Control-Allow-Origin a preflight from `origin` gets.
async fn allowed(app: axum::Router, origin: &str) -> Option<String> {
    let req = Request::builder()
        .method("OPTIONS")
        .uri("/auth/login")
        .header("origin", origin)
        .header("access-control-request-method", "POST")
        .body(Body::empty())
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert!(res.status() == StatusCode::OK || res.status() == StatusCode::NO_CONTENT);
    res.headers()
        .get("access-control-allow-origin")
        .map(|v| v.to_str().unwrap().to_string())
}

#[tokio::test]
async fn a_wildcard_allows_any_origin() {
    assert!(allowed(app("*"), "http://a.test").await.is_some());
    assert!(allowed(app("http://b.test, *"), "http://a.test")
        .await
        .is_some());
}

#[tokio::test]
async fn a_list_allows_only_its_origins() {
    let list = "http://a.test,http://b.test";
    assert_eq!(
        allowed(app(list), "http://b.test").await.as_deref(),
        Some("http://b.test")
    );
    assert_eq!(allowed(app(list), "http://c.test").await, None);
}
