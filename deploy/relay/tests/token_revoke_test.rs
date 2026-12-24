//! Ending tokens before they expire: a client logs its own token out, an
//! admin revokes every token of a user, and expired tokens are dropped
//! from memory instead of piling up.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use clasp_core::security::{CpskValidator, Scope, TokenInfo, TokenValidator, ValidationResult};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tower::ServiceExt;

use clasp_relay::auth::{admin_router, auth_router, AuthState};

const ADMIN: &str = "cpsk_adminadminadminadminadminadmi";

fn setup() -> (axum::Router, Arc<CpskValidator>) {
    let validator = Arc::new(CpskValidator::new());
    let admin = TokenInfo::new(ADMIN.into(), vec![Scope::parse("admin:/**").unwrap()]);
    validator.register_without_default_ttl(ADMIN.into(), admin);
    let state = AuthState::new(
        ":memory:",
        Arc::clone(&validator),
        Some(vec!["read:/**".to_string()]),
        Default::default(),
    )
    .unwrap();
    let state = Arc::new(state);
    let app = auth_router(Arc::clone(&state), None).merge(admin_router(state));
    (app, validator)
}

async fn post(
    app: &axum::Router,
    uri: &str,
    bearer: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(bearer) = bearer {
        req = req.header("authorization", format!("Bearer {bearer}"));
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(json!({})))
}

fn valid(validator: &CpskValidator, token: &str) -> bool {
    matches!(validator.validate(token), ValidationResult::Valid(_))
}

#[tokio::test]
async fn logout_ends_the_token() {
    let (app, validator) = setup();
    let (_, guest) = post(&app, "/auth/guest", None, json!({})).await;
    let token = guest["token"].as_str().unwrap();
    assert!(valid(&validator, token));

    let (status, _) = post(&app, "/auth/logout", Some(token), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!valid(&validator, token));

    let (status, _) = post(&app, "/auth/logout", Some(token), json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post(&app, "/auth/logout", None, json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_admin_revokes_every_token_of_a_user() {
    let (app, validator) = setup();
    let (_, first) = post(&app, "/auth/guest", None, json!({})).await;
    let user = first["user_id"].as_str().unwrap();
    let (_, second) = post(
        &app,
        "/auth/guest",
        None,
        json!({ "user_id": user, "guest_secret": first["guest_secret"] }),
    )
    .await;
    let (_, other) = post(&app, "/auth/guest", None, json!({})).await;
    let tokens = [
        first["token"].as_str().unwrap(),
        second["token"].as_str().unwrap(),
    ];

    let (status, _) = post(
        &app,
        "/auth/revoke",
        Some(other["token"].as_str().unwrap()),
        json!({ "subject": user }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "not an admin");
    assert!(tokens.iter().all(|t| valid(&validator, t)));

    let (status, body) = post(
        &app,
        "/auth/revoke",
        Some(ADMIN),
        json!({ "subject": user }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["revoked"], 2);
    assert!(tokens.iter().all(|t| !valid(&validator, t)));
    assert!(valid(&validator, other["token"].as_str().unwrap()));
    assert!(valid(&validator, ADMIN));
}

#[test]
fn expired_tokens_are_pruned() {
    let validator = CpskValidator::new();
    let mut old = TokenInfo::new("old".into(), vec![]);
    old.expires_at = Some(SystemTime::now() - Duration::from_secs(1));
    validator.register_without_default_ttl("cpsk_old".into(), old);
    let mut live = TokenInfo::new("live".into(), vec![]);
    live.expires_at = Some(SystemTime::now() + Duration::from_secs(3600));
    validator.register_without_default_ttl("cpsk_live".into(), live);
    validator
        .register_without_default_ttl("cpsk_forever".into(), TokenInfo::new("f".into(), vec![]));

    assert_eq!(clasp_relay::cpsk::prune_expired(&validator), 1);
    assert!(!validator.exists("cpsk_old"));
    assert!(validator.exists("cpsk_live"));
    assert!(validator.exists("cpsk_forever"));
}
