//! Access control of the HTTP bridge server: who may call it (a bearer
//! token), which browser origins may call it (CORS), and where it may
//! listen without a token (loopback only, unless allowed).
//!
//! Until 5.0 the server listened on 0.0.0.0, took no credentials, and
//! answered CORS for any origin, so any web page a user visited, and
//! anyone on the network, could read and write signals through it.

use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::net::SocketAddr;
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};

use crate::{BridgeError, Result};

/// Refuse a listen address reachable from other machines without a token,
/// unless `allow_unauthenticated` says so.
pub fn check_bind(
    addr: &SocketAddr,
    token: Option<&str>,
    allow_unauthenticated: bool,
) -> Result<()> {
    if addr.ip().is_loopback() || token.is_some_and(|t| !t.is_empty()) || allow_unauthenticated {
        return Ok(());
    }
    Err(BridgeError::Other(format!(
        "HTTP bridge on {addr} would take reads and writes from the network without credentials: \
         set a token, listen on 127.0.0.1, or allow unauthenticated access explicitly"
    )))
}

/// CORS for the listed origins only; `*` allows any origin. No origins, no
/// CORS headers: browsers then let only same-origin pages call the server.
pub fn cors_layer(origins: &[String]) -> Option<CorsLayer> {
    if origins.is_empty() {
        return None;
    }
    let layer = CorsLayer::new()
        .allow_methods(Any)
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    if origins.iter().any(|o| o == "*") {
        return Some(layer.allow_origin(Any));
    }
    let list: Vec<HeaderValue> = origins.iter().filter_map(|o| o.parse().ok()).collect();
    Some(layer.allow_origin(list))
}

/// Paths that answer without a token.
#[derive(Clone)]
pub struct Guard {
    token: Arc<str>,
    health_path: Arc<str>,
}

impl Guard {
    pub fn new(token: &str, base_path: &str) -> Self {
        Self {
            token: token.into(),
            health_path: format!("{base_path}/health").into(),
        }
    }
}

fn token_matches(expected: &[u8], given: &[u8]) -> bool {
    expected.len() == given.len()
        && expected
            .iter()
            .zip(given)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Middleware: `Authorization: Bearer <token>` on every request but health
/// and CORS preflight.
pub async fn require_token(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if request.uri().path() == &*guard.health_path
        || request.method() == axum::http::Method::OPTIONS
    {
        return next.run(request).await;
    }
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if token_matches(guard.token.as_bytes(), given.as_bytes()) {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "missing or wrong token",
        )
            .into_response()
    }
}
