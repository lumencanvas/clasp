//! A token from one relay's auth endpoint works on another relay that has the
//! same --token-signing-key, with no store shared between them.

#![cfg(all(unix, feature = "caps"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::{free_port, RelayProcess};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Scopes for every user, and one write rule that needs the user id: only
/// the owner may write /profile/{owner}/name.
const APP_CONFIG: &str = r#"{
  "scopes": ["read:/**", "write:/**"],
  "write_rules": [
    {
      "path": "/profile/{owner}/name",
      "checks": [{ "type": "segment_equals_session", "segment": "owner" }]
    }
  ]
}"#;

struct Pod {
    relay: RelayProcess,
    auth_port: u16,
}

fn start_pod(dir: &Path, key: Option<&Path>) -> Pod {
    let auth_port = free_port();
    let app_config = dir.join("app.json");
    std::fs::write(&app_config, APP_CONFIG).unwrap();
    let auth_db = dir.join(format!("auth-{auth_port}.db"));
    let mut args = vec![
        "--auth-port".to_string(),
        auth_port.to_string(),
        "--auth-db".to_string(),
        auth_db.display().to_string(),
        "--app-config".to_string(),
        app_config.display().to_string(),
    ];
    if let Some(key) = key {
        args.push("--token-signing-key".into());
        args.push(key.display().to_string());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let relay = RelayProcess::start(&args);
    wait_for_port(auth_port, &relay);
    Pod { relay, auth_port }
}

fn wait_for_port(port: u16, relay: &RelayProcess) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("auth port {port} never opened. Log:\n{}", relay.log());
}

fn write_key(path: &Path, seed: u8) {
    let hex: String = [seed; 32].iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(path, hex).unwrap();
}

/// POST /auth/guest and return (token, user_id).
async fn guest_login(auth_port: u16) -> (String, String) {
    let body = r#"{"name":"guest"}"#;
    let request = format!(
        "POST /auth/guest HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", auth_port))
        .await
        .expect("connect to auth port");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, json) = response
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("bad HTTP response: {response}"));
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "guest login failed: {response}"
    );
    let json: serde_json::Value = serde_json::from_str(json.trim()).expect("JSON body");
    (
        json["token"].as_str().expect("token").to_string(),
        json["user_id"].as_str().expect("user_id").to_string(),
    )
}

async fn connect(pod: &Pod, token: &str) -> Result<Clasp, String> {
    Clasp::builder(&pod.relay.url())
        .name("signed-token-test")
        .token(token)
        .reconnect(false)
        .connect()
        .await
        .map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_on_one_pod_is_accepted_by_another_pod_with_the_same_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("token.key");
    write_key(&key, 42);
    let other_key = dir.path().join("other.key");
    write_key(&other_key, 43);

    let pod_a = start_pod(dir.path(), Some(&key));
    let pod_b = start_pod(dir.path(), Some(&key));
    let stranger = start_pod(dir.path(), Some(&other_key));
    let cpsk_only = start_pod(dir.path(), None);

    let (token, user_id) = guest_login(pod_a.auth_port).await;
    assert!(
        token.starts_with("rtk_"),
        "expected a signed token, got {token}"
    );

    // Pod A issued it and never told pod B; pod B accepts it anyway.
    let client = connect(&pod_b, &token)
        .await
        .unwrap_or_else(|e| panic!("pod B rejected pod A's token: {e}\n{}", pod_b.relay.log()));

    // The user id travels in the token, so pod B's write rules apply to it:
    // the user may write their own profile and not someone else's.
    let own = format!("/profile/{user_id}/name");
    client.set(&own, "me").await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Value::String(s)) = client.get(&own).await {
            if s == "me" {
                break;
            }
        }
        assert!(Instant::now() < deadline, "own write never landed on pod B");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.clear_error();
    client
        .set("/profile/someone-else/name", "not me")
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while client.last_error().is_none() {
        assert!(
            Instant::now() < deadline,
            "write to another user's profile was not rejected"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.close().await;

    // A pod with another key, and a pod that only knows CPSK tokens, refuse it.
    assert!(
        connect(&stranger, &token).await.is_err(),
        "a pod with another key accepted the token"
    );
    assert!(
        connect(&cpsk_only, &token).await.is_err(),
        "a CPSK-only pod accepted the token"
    );
}
