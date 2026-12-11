//! Which client the auth rate limits count. Behind a reverse proxy every
//! request comes from the proxy, so without `--trusted-proxy` one client
//! could lock everyone out; with it, the client is the first address in
//! X-Forwarded-For that is not a trusted proxy. IPv6 clients are counted
//! per /64, since one host usually holds a whole /64.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use clasp_core::security::CpskValidator;
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;

use clasp_relay::auth::{auth_router, AuthState, Cidr};

/// Guest requests one address may make per window (the default).
const MAX: usize = 10;

fn app(trusted: &[&str]) -> axum::Router {
    let state = AuthState::new(
        ":memory:",
        Arc::new(CpskValidator::new()),
        Some(vec!["read:/**".to_string()]),
        Default::default(),
    )
    .unwrap()
    .with_trusted_proxies(trusted.iter().map(|c| c.parse().unwrap()).collect());
    auth_router(Arc::new(state), None)
}

/// POST /auth/guest from `peer`, with `forwarded` as X-Forwarded-For.
async fn guest(app: &axum::Router, peer: &str, forwarded: Option<&str>) -> StatusCode {
    let mut req = Request::builder()
        .method("POST")
        .uri("/auth/guest")
        .header("content-type", "application/json");
    if let Some(forwarded) = forwarded {
        req = req.header("x-forwarded-for", forwarded);
    }
    let mut req = req.body(Body::from("{}")).unwrap();
    let peer: SocketAddr = peer.parse().unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn behind_a_trusted_proxy_each_client_has_its_own_limit() {
    let app = app(&["127.0.0.1/32"]);
    for _ in 0..MAX {
        assert_eq!(
            guest(&app, "127.0.0.1:40000", Some("198.51.100.7")).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        guest(&app, "127.0.0.1:40000", Some("198.51.100.7")).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    // Another client behind the same proxy is not locked out.
    assert_eq!(
        guest(&app, "127.0.0.1:40000", Some("203.0.113.9")).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn the_rightmost_untrusted_hop_is_the_client() {
    let app = app(&["127.0.0.1/32", "10.0.0.0/8"]);
    // A client cannot escape its limit by putting addresses of its own in
    // front: the proxies append, so the client is the last untrusted hop.
    for i in 0..MAX {
        let forwarded = format!("192.0.2.{i}, 198.51.100.7, 10.1.2.3");
        assert_eq!(
            guest(&app, "127.0.0.1:40000", Some(&forwarded)).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        guest(&app, "127.0.0.1:40000", Some("192.0.2.99, 198.51.100.7")).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn forwarded_for_from_an_untrusted_peer_is_ignored() {
    let app = app(&["127.0.0.1/32"]);
    for i in 0..MAX {
        let forwarded = format!("192.0.2.{i}");
        assert_eq!(
            guest(&app, "198.51.100.7:40000", Some(&forwarded)).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        guest(&app, "198.51.100.7:40000", Some("192.0.2.200")).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn ipv6_clients_are_counted_per_64() {
    let app = app(&[]);
    for i in 0..MAX {
        let peer = format!("[2001:db8:1:2::{:x}]:40000", i + 1);
        assert_eq!(guest(&app, &peer, None).await, StatusCode::OK);
    }
    assert_eq!(
        guest(&app, "[2001:db8:1:2:ffff::1]:40000", None).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        guest(&app, "[2001:db8:1:3::1]:40000", None).await,
        StatusCode::OK
    );
}

#[test]
fn cidr_parsing() {
    let net: Cidr = "10.0.0.0/8".parse().unwrap();
    assert!(net.contains("10.200.0.1".parse().unwrap()));
    assert!(!net.contains("11.0.0.1".parse().unwrap()));
    let host: Cidr = "::1".parse().unwrap();
    assert!(host.contains("::1".parse().unwrap()));
    assert!(!host.contains("::2".parse().unwrap()));
    let v6: Cidr = "fd00::/8".parse().unwrap();
    assert!(v6.contains("fd12::1".parse().unwrap()));
    assert!(!v6.contains("10.0.0.1".parse().unwrap()));
    assert!("10.0.0.0/33".parse::<Cidr>().is_err());
    assert!("nonsense".parse::<Cidr>().is_err());
}
