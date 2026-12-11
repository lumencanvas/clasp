//! Guest identities belong to whoever the relay issued them to. A guest id
//! is public (presence, addresses), so knowing it must not be enough to
//! get a token for it: reusing one takes the `guest_secret` the relay
//! returned when it created the id, and so does registering it.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clasp_core::security::CpskValidator;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState};

fn setup_app() -> axum::Router {
    let state = Arc::new(
        AuthState::new(
            ":memory:",
            Arc::new(CpskValidator::new()),
            Some(vec![
                "read:/**".to_string(),
                "write:/u/{userId}/**".to_string(),
            ]),
            Default::default(),
        )
        .unwrap(),
    );
    auth_router(state, None)
}

async fn post(app: &axum::Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(json!({})))
}

/// A new guest: (user_id, guest_secret).
async fn new_guest(app: &axum::Router) -> (String, String) {
    let (status, body) = post(app, "/auth/guest", json!({ "name": "owner" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        body["user_id"].as_str().unwrap().to_string(),
        body["guest_secret"]
            .as_str()
            .expect("a new guest gets a secret")
            .to_string(),
    )
}

#[tokio::test]
async fn an_issued_guest_id_needs_its_secret() {
    let app = setup_app();
    let (id, secret) = new_guest(&app).await;

    let (status, _) = post(&app, "/auth/guest", json!({ "user_id": id })).await;
    assert_eq!(status, StatusCode::CONFLICT, "no secret");

    let (status, _) = post(
        &app,
        "/auth/guest",
        json!({ "user_id": id, "guest_secret": "0".repeat(64) }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "wrong secret");

    let (status, body) = post(
        &app,
        "/auth/guest",
        json!({ "user_id": id, "guest_secret": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user_id"], id.as_str());
    assert!(body["token"].is_string());
    assert!(
        body.get("guest_secret").is_none(),
        "the secret is sent once"
    );
}

#[tokio::test]
async fn a_client_cannot_choose_an_unknown_id() {
    let app = setup_app();
    let (status, _) = post(
        &app,
        "/auth/guest",
        json!({ "user_id": "u-12345-abcdef", "name": "legit" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_short_user_id_does_not_panic() {
    let app = setup_app();
    let (status, _) = post(&app, "/auth/guest", json!({ "user_id": "abc" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn registering_a_guest_id_needs_its_secret() {
    let app = setup_app();
    let (id, secret) = new_guest(&app).await;

    let (status, _) = post(
        &app,
        "/auth/register",
        json!({ "username": "thief", "password": "secret123", "user_id": id }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "no secret");

    let (status, body) = post(
        &app,
        "/auth/register",
        json!({
            "username": "owner",
            "password": "secret123",
            "user_id": id,
            "guest_secret": secret,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user_id"], id.as_str());

    // The id is a registered user's now; the guest secret no longer works.
    let (status, _) = post(
        &app,
        "/auth/guest",
        json!({ "user_id": id, "guest_secret": secret }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn registering_with_an_unknown_id_is_refused() {
    let app = setup_app();
    let (status, _) = post(
        &app,
        "/auth/register",
        json!({ "username": "someone", "password": "secret123", "user_id": "u-chosen-by-me" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}
