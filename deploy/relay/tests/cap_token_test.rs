//! Capability tokens against a running relay: the trust anchor given as a
//! public key file, and a token whose write scope is limited to a signal
//! type.

#![cfg(all(unix, feature = "caps"))]

mod common;

use clasp_caps::CapabilityToken;
use clasp_client::Clasp;
use common::{free_port, RelayProcess};
use ed25519_dalek::SigningKey;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn anchor() -> SigningKey {
    SigningKey::from_bytes(&[11u8; 32])
}

fn token(key: &SigningKey, scopes: &[&str]) -> String {
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    CapabilityToken::create_root(
        key,
        scopes.iter().map(|s| s.to_string()).collect(),
        expires,
        None,
    )
    .unwrap()
    .encode()
    .unwrap()
}

async fn connect(relay: &RelayProcess, token: &str) -> Result<Clasp, String> {
    Clasp::builder(&relay.url())
        .name("cap-token-test")
        .token(token)
        .reconnect(false)
        .connect()
        .await
        .map_err(|e| e.to_string())
}

/// Wait up to two seconds for the relay to answer a refused write.
async fn refused(client: &Clasp) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if client.last_error().is_some() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// The relay only needs the anchor's public key: a file holding its 32 raw
/// bytes. Tokens it signed are accepted, and held to a write scope limited
/// to params.
#[tokio::test(flavor = "multi_thread")]
async fn a_public_key_anchor_admits_tokens_held_to_typed_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let anchor_file = dir.path().join("root.pub");
    std::fs::write(&anchor_file, anchor().verifying_key().to_bytes()).unwrap();
    let auth_db = dir.path().join("auth.db");
    let auth_port = free_port().to_string();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port,
        "--auth-db",
        auth_db.to_str().unwrap(),
        "--trust-anchor",
        anchor_file.to_str().unwrap(),
        "--no-guest",
        "--no-register",
    ]);

    let stranger = SigningKey::from_bytes(&[12u8; 32]);
    assert!(
        connect(&relay, &token(&stranger, &["read:/**"])).await.is_err(),
        "a token from another key was accepted"
    );

    let client = connect(&relay, &token(&anchor(), &["write[param]:/mix/**"]))
        .await
        .unwrap_or_else(|e| panic!("anchor token rejected: {e}\n{}", relay.log()));

    client.set("/mix/a", 1.0).await.unwrap();
    assert!(!refused(&client).await, "a param write was refused");

    client.emit("/mix/a", 1.0).await.unwrap();
    assert!(refused(&client).await, "an event got through a param-only scope");
    client.close().await;
}
