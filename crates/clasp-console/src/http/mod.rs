//! The console's HTTP surface: a JSON API under `/api`, a WebSocket for
//! the signal tap, and the web UI for everything else.

mod assets;
mod auth;
mod guard;
mod people;
mod router_api;
mod tap;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;
use serde::Serialize;

use crate::accounts::AccountError;
use crate::State;

pub(crate) type Shared = Arc<State>;

/// An API failure: a status and words for the person.
pub(crate) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("No such {what}."))
    }
}

impl From<AccountError> for ApiError {
    fn from(error: AccountError) -> Self {
        let status = match &error {
            AccountError::Invalid(_) => StatusCode::BAD_REQUEST,
            AccountError::Denied => StatusCode::UNAUTHORIZED,
            AccountError::Wait(_) => StatusCode::TOO_MANY_REQUESTS,
            AccountError::Locked => StatusCode::LOCKED,
            AccountError::Busy => StatusCode::SERVICE_UNAVAILABLE,
            AccountError::Forbidden(_) => StatusCode::FORBIDDEN,
            AccountError::Internal(reason) => {
                tracing::error!("Console: {reason}");
                return Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Something failed on the server. Its log says what.",
                );
            }
        };
        Self::new(status, error.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        (
            self.status,
            Json(Body {
                error: self.message,
            }),
        )
            .into_response()
    }
}

pub(crate) type ApiResult<T> = Result<Json<T>, ApiError>;

/// One sample of the router's counts, for the overview's history.
#[derive(Clone, Copy, Serialize)]
pub(crate) struct Sample {
    /// Seconds since the Unix epoch.
    at: u64,
    sessions: usize,
    subscriptions: usize,
    params: usize,
}

/// The last ten minutes of samples, one every two seconds.
#[derive(Default)]
pub(crate) struct History {
    samples: Mutex<VecDeque<Sample>>,
}

const SAMPLE_EVERY: Duration = Duration::from_secs(2);
const SAMPLES_KEPT: usize = 300;

impl History {
    pub(crate) fn snapshot(&self) -> Vec<Sample> {
        self.samples.lock().unwrap().iter().copied().collect()
    }

    fn push(&self, sample: Sample) {
        let mut samples = self.samples.lock().unwrap();
        if samples.len() == SAMPLES_KEPT {
            samples.pop_front();
        }
        samples.push_back(sample);
    }
}

/// Sample the router's counts until the console is dropped.
pub(crate) fn spawn_sampler(state: Shared) {
    let weak = Arc::downgrade(&state);
    drop(state);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SAMPLE_EVERY);
        loop {
            tick.tick().await;
            let Some(state) = weak.upgrade() else { return };
            let stats = state.router.stats();
            state.history.push(Sample {
                at: crate::files::now(),
                sessions: stats.sessions,
                subscriptions: stats.subscriptions,
                params: stats.params,
            });
        }
    });
}

pub(crate) fn routes(state: Shared) -> axum::Router {
    let api = axum::Router::new()
        .route("/state", get(auth::state))
        .route("/setup", post(auth::setup))
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/password", post(auth::change_password))
        .route("/overview", get(router_api::overview))
        .route("/host", get(router_api::host))
        .route("/sessions", get(router_api::sessions))
        .route("/sessions/{id}", get(router_api::session))
        .route("/sessions/{id}/disconnect", post(router_api::disconnect))
        .route("/params", get(router_api::params).post(router_api::set))
        .route("/tap", get(tap::upgrade))
        .route("/people", get(people::list).post(people::add))
        .route(
            "/people/{name}",
            axum::routing::patch(people::change).delete(people::remove),
        )
        .route("/audit", get(people::audit))
        .fallback(|| async { ApiError::not_found("API route") })
        .layer(middleware::from_fn(no_store))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            guard::same_origin,
        ));
    axum::Router::new()
        .nest("/api", api)
        .fallback(assets::serve)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            guard::known_host,
        ))
        .with_state(state)
}

/// Nothing under `/api` is cached.
async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                   img-src 'self' data:; font-src 'self'; connect-src 'self'; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'";

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    response
}

#[cfg(test)]
#[path = "../http_tests.rs"]
mod tests;
