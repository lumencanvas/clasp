//! HTTP Integration Tests
//!
//! These tests exercise the real HTTP bridge end-to-end:
//! - REST API -> CLASP SET/PUBLISH
//! - GET -> CLASP internal state
//! - Basic JSON body parsing and response formatting
//!
//! They do not depend on external services; everything runs locally.

use clasp_bridge::http::{HttpBridge, HttpBridgeConfig, HttpMode};
use clasp_bridge::{Bridge, BridgeEvent};
use clasp_test_utils::TestRouter;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// Helper to find an available port for the HTTP server
async fn find_http_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// Test environment that manages the HTTP bridge lifecycle
struct TestEnv {
    #[allow(dead_code)]
    router: TestRouter,
    bridge: HttpBridge,
    base_url: String,
}

impl TestEnv {
    async fn start() -> Self {
        // Start in-process router
        let router = TestRouter::start().await;

        // Start HTTP bridge server on random port
        let http_port = find_http_port().await;
        let http_url = format!("127.0.0.1:{}", http_port);

        let config = HttpBridgeConfig {
            mode: HttpMode::Server,
            url: http_url.clone(),
            ..Default::default()
        };

        let mut bridge = HttpBridge::new(config);
        let mut rx: mpsc::Receiver<BridgeEvent> =
            bridge.start().await.expect("Failed to start HTTP bridge");

        // Wait for the HTTP server to be ready (Connected event)
        let timeout = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = rx.recv().await {
                if matches!(event, BridgeEvent::Connected) {
                    return true;
                }
            }
            false
        })
        .await
        .expect("Timeout waiting for HTTP server to start");

        assert!(timeout, "HTTP server did not send Connected event");

        // Continue draining bridge events in the background
        tokio::spawn(async move {
            while let Some(_event) = rx.recv().await {
                // In a real deployment these events would be forwarded to the router.
                // For this test harness we only need the channel to stay open.
            }
        });

        Self {
            router,
            bridge,
            base_url: format!("http://{}", http_url),
        }
    }

    async fn stop(mut self) {
        let _ = self.bridge.stop().await;
    }
}

#[tokio::test]
async fn test_http_put_sets_clasp_signal() {
    let env = TestEnv::start().await;

    // PUT /api/foo/bar with a JSON body sets /http/foo/bar.
    let client = reqwest::Client::new();
    let url = format!("{}/api/foo/bar", env.base_url);
    let body = serde_json::json!({ "value": 0.75 });

    let resp = client
        .put(&url)
        .json(&body)
        .send()
        .await
        .expect("PUT request failed");
    assert!(
        resp.status().is_success(),
        "Unexpected status: {}",
        resp.status()
    );

    // GET of the same path returns the value.
    let get_url = format!("{}/api/foo/bar", env.base_url);
    let get_resp = client
        .get(&get_url)
        .send()
        .await
        .expect("GET request failed");
    let status = get_resp.status();
    let body_text = get_resp.text().await.expect("Failed to read response body");
    assert!(
        status.is_success(),
        "GET status: {} body: {}",
        status,
        body_text
    );

    let json: serde_json::Value =
        serde_json::from_str(&body_text).expect("Failed to parse JSON response");
    let val = json
        .get("value")
        .and_then(|v| v.as_f64())
        .expect("Missing or non-f64 value field");

    assert!((val - 0.75).abs() < 1e-6, "Expected 0.75, got {}", val);
    assert_eq!(
        json.get("address").and_then(|v| v.as_str()),
        Some("/http/foo/bar")
    );

    env.stop().await;
}

/// Values the router delivers are cached under their full address. GET
/// finds them both at the path under the namespace (GET /api/foo for
/// /http/foo) and, as before, at the path as a whole address
/// (GET /api/http/foo, GET /api/lights/x).
#[tokio::test]
async fn test_http_get_reads_router_values_at_old_and_new_paths() {
    let env = TestEnv::start().await;
    let set = |address: &str, value: f64| {
        clasp_core::Message::Set(clasp_core::SetMessage {
            address: address.to_string(),
            value: clasp_core::Value::Float(value),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    };
    env.bridge.send(set("/http/foo", 0.5)).await.unwrap();
    env.bridge.send(set("/lights/x", 0.25)).await.unwrap();

    let client = reqwest::Client::new();
    for (path, address, value) in [
        ("foo", "/http/foo", 0.5),
        ("http/foo", "/http/foo", 0.5),
        ("lights/x", "/lights/x", 0.25),
    ] {
        let resp = client
            .get(format!("{}/api/{}", env.base_url, path))
            .send()
            .await
            .expect("GET failed");
        assert!(
            resp.status().is_success(),
            "GET /api/{} was {}",
            path,
            resp.status()
        );
        let json: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(json["address"], address, "GET /api/{}", path);
        assert_eq!(json["value"], value, "GET /api/{}", path);
    }
    let missing = client
        .get(format!("{}/api/nothing", env.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);

    env.stop().await;
}

#[tokio::test]
async fn test_http_post_publishes_event() {
    let env = TestEnv::start().await;

    // POST /api/http/events/cue with JSON should create an Event-style message internally.
    // For now we assert on the HTTP contract (status + echo of payload), and rely on the
    // bridge's own unit tests for exact CLASP message wiring.
    let client = reqwest::Client::new();
    let url = format!("{}/api/http/events/cue", env.base_url);
    let body = serde_json::json!({ "id": "intro" });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .expect("POST request failed");
    assert!(
        resp.status().is_success(),
        "Unexpected status: {}",
        resp.status()
    );

    let json: serde_json::Value = resp.json().await.expect("Failed to parse JSON response");
    assert_eq!(
        json.get("status").and_then(|v| v.as_str()),
        Some("published"),
        "Expected status: \"published\" in response"
    );

    env.stop().await;
}
