//! Access control of the HTTP bridge server: bearer token, CORS for listed
//! origins only, loopback by default, and no unauthenticated listener
//! reachable from the network unless allowed.

#![cfg(feature = "http")]

use clasp_bridge::http::{HttpBridge, HttpBridgeConfig, HttpMode};
use clasp_bridge::{Bridge, BridgeEvent};
use std::time::Duration;
use tokio::net::TcpListener;

async fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Start a server bridge with `config` on a free loopback port.
async fn serve(mut config: HttpBridgeConfig) -> (HttpBridge, String) {
    let port = free_port().await;
    config.mode = HttpMode::Server;
    config.url = format!("127.0.0.1:{port}");
    let mut bridge = HttpBridge::new(config);
    let mut rx = bridge.start().await.expect("start");
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = rx.recv().await {
            if matches!(event, BridgeEvent::Connected) {
                return;
            }
        }
    })
    .await
    .expect("server up");
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    (bridge, format!("http://127.0.0.1:{port}"))
}

#[test]
fn the_default_listens_on_loopback() {
    assert_eq!(HttpBridgeConfig::default().url, "127.0.0.1:3000");
}

#[tokio::test]
async fn a_token_guards_every_route_but_health() {
    let (mut bridge, base) = serve(HttpBridgeConfig {
        auth_token: Some("s3cret".into()),
        ..Default::default()
    })
    .await;
    let http = reqwest::Client::new();

    let health = http.get(format!("{base}/api/health")).send().await.unwrap();
    assert_eq!(health.status(), 200);

    for req in [
        http.get(format!("{base}/api/signals")),
        http.put(format!("{base}/api/a/b"))
            .json(&serde_json::json!(1)),
        http.get(format!("{base}/api/signals")).bearer_auth("wrong"),
    ] {
        assert_eq!(req.send().await.unwrap().status(), 401);
    }

    let ok = http
        .put(format!("{base}/api/a/b"))
        .bearer_auth("s3cret")
        .json(&serde_json::json!(1))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    let _ = bridge.stop().await;
}

#[tokio::test]
async fn cors_answers_only_listed_origins() {
    let http = reqwest::Client::new();
    let allow = |r: &reqwest::Response| {
        r.headers()
            .get("access-control-allow-origin")
            .map(|v| v.to_str().unwrap().to_string())
    };

    // No origins listed: no CORS headers for anyone.
    let (mut none, base) = serve(HttpBridgeConfig::default()).await;
    let r = http
        .get(format!("{base}/api/signals"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(allow(&r), None);
    let _ = none.stop().await;

    // One origin listed: that one, and no other.
    let (mut one, base) = serve(HttpBridgeConfig {
        cors_origins: vec!["https://show.example".into()],
        ..Default::default()
    })
    .await;
    for (origin, expected) in [
        (
            "https://show.example",
            Some("https://show.example".to_string()),
        ),
        ("https://evil.example", None),
    ] {
        let r = http
            .get(format!("{base}/api/signals"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(allow(&r), expected, "{origin}");
    }
    let _ = one.stop().await;
}

#[tokio::test]
async fn a_network_listener_without_a_token_does_not_start() {
    let port = free_port().await;
    let open = HttpBridgeConfig {
        url: format!("0.0.0.0:{port}"),
        ..Default::default()
    };
    let err = HttpBridge::new(open.clone()).start().await.err().unwrap();
    assert!(err.to_string().contains("without credentials"), "{err}");

    for allowed in [
        HttpBridgeConfig {
            auth_token: Some("t".into()),
            ..open.clone()
        },
        HttpBridgeConfig {
            allow_unauthenticated: true,
            ..open.clone()
        },
    ] {
        let mut bridge = HttpBridge::new(allowed);
        assert!(bridge.start().await.is_ok());
        let _ = bridge.stop().await;
    }
}

#[tokio::test]
async fn the_factory_takes_token_and_origins_from_options() {
    use clasp_bridge::{create_bridge, BridgeSpec};
    let spec = |addr: String, options: serde_json::Value| BridgeSpec {
        id: "h".into(),
        protocol: "http".into(),
        addr,
        target: "clasp".into(),
        target_addr: "internal".into(),
        options: Some(options),
    };

    let port = free_port().await;
    let mut open = create_bridge(spec(format!("0.0.0.0:{port}"), serde_json::json!({}))).unwrap();
    assert!(open.start().await.is_err());

    let port = free_port().await;
    let mut guarded = create_bridge(spec(
        format!("127.0.0.1:{port}"),
        serde_json::json!({ "token": "t0k", "cors_origins": ["https://show.example"] }),
    ))
    .unwrap();
    let mut rx = guarded.start().await.unwrap();
    while !matches!(rx.recv().await, Some(BridgeEvent::Connected)) {}
    let http = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/signals");
    let denied = http.get(&url).send().await.unwrap();
    assert_eq!(denied.status(), 401);
    let ok = http
        .get(&url)
        .bearer_auth("t0k")
        .header("Origin", "https://show.example")
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(
        ok.headers()["access-control-allow-origin"],
        "https://show.example"
    );
    let _ = guarded.stop().await;
}
