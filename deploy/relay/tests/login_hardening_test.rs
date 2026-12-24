//! Login under attack: failures from one address keep counting after a
//! success, failures against one user slow that user's logins down instead
//! of locking the user out, a missing user costs as much as a wrong
//! password, and password hashing does not stall the runtime.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use clasp_core::security::CpskValidator;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState};

/// Failed logins one address or one user may have per window (the default).
const MAX: usize = 5;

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

async fn post(app: &axum::Router, uri: &str, from: &str, body: Value) -> StatusCode {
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

async fn register(app: &axum::Router, user: &str) {
    let body = json!({ "username": user, "password": "right-password" });
    // Each from its own address, so registration limits stay out of the way.
    let from = format!("192.0.2.{}:1000", user.len() + 100);
    assert_eq!(
        post(app, "/auth/register", &from, body).await,
        StatusCode::OK
    );
}

async fn login(app: &axum::Router, from: &str, user: &str, password: &str) -> StatusCode {
    let body = json!({ "username": user, "password": password });
    post(app, "/auth/login", from, body).await
}

#[tokio::test]
async fn a_success_does_not_clear_the_address_counter() {
    let app = app();
    register(&app, "mine").await;
    let from = "198.51.100.7:1000";
    for i in 0..MAX - 1 {
        let user = format!("guess{i}");
        assert_eq!(
            login(&app, from, &user, "x").await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login(&app, from, "mine", "right-password").await,
        StatusCode::OK
    );
    assert_eq!(
        login(&app, from, "guess9", "x").await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, from, "guess10", "x").await,
        StatusCode::TOO_MANY_REQUESTS,
        "the success must not have reset the count of failures"
    );
}

#[tokio::test]
async fn failures_against_a_user_delay_it_instead_of_locking_it_out() {
    let app = app();
    register(&app, "victim").await;
    // An attacker spreads its guesses over addresses.
    for i in 0..MAX {
        let from = format!("203.0.113.{i}:1000");
        assert_eq!(
            login(&app, &from, "victim", "wrong").await,
            StatusCode::UNAUTHORIZED
        );
    }
    let start = Instant::now();
    assert_eq!(
        login(&app, "198.51.100.50:1000", "victim", "right-password").await,
        StatusCode::OK,
        "the owner still gets in"
    );
    assert!(
        start.elapsed() >= Duration::from_millis(200),
        "but only after a delay"
    );
}

#[tokio::test]
async fn a_missing_user_costs_as_much_as_a_wrong_password() {
    let app = app();
    register(&app, "present").await;
    let time = |user: &'static str, from: &'static str| {
        let app = app.clone();
        async move {
            let start = Instant::now();
            assert_eq!(
                login(&app, from, user, "wrong").await,
                StatusCode::UNAUTHORIZED
            );
            start.elapsed()
        }
    };
    let wrong_password = time("present", "198.51.100.1:1000").await;
    let missing_user = time("absent", "198.51.100.2:1000").await;
    assert!(
        missing_user * 2 >= wrong_password,
        "missing user {missing_user:?}, wrong password {wrong_password:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn hashing_does_not_block_other_requests() {
    let app = app();
    register(&app, "slow").await;
    let start = Instant::now();
    let login_done = async {
        login(&app, "198.51.100.1:1000", "slow", "wrong").await;
        start.elapsed()
    };
    let guest_done = async {
        // Let the login reach its password check first.
        tokio::task::yield_now().await;
        post(&app, "/auth/guest", "198.51.100.2:1000", json!({})).await;
        start.elapsed()
    };
    let (login_done, guest_done) = tokio::join!(login_done, guest_done);
    assert!(
        guest_done < login_done,
        "guest {guest_done:?} waited for the login's hashing ({login_done:?})"
    );
}
