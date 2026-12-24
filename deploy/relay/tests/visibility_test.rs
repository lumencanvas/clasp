//! The chat app config's visibility rules hold for live traffic, not only
//! for snapshots: a reader of `/chat/room/**` sees no room it has not
//! joined and never a room password hash, whichever way the value reaches
//! it.

#![cfg(unix)]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::{free_port, RelayProcess};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

struct Chat {
    relay: RelayProcess,
    auth_port: u16,
    _dir: tempfile::TempDir,
}

fn start_chat_relay() -> Chat {
    let dir = tempfile::tempdir().unwrap();
    let auth_port = free_port();
    let auth_db = dir.path().join("auth.db");
    let config = concat!(env!("CARGO_MANIFEST_DIR"), "/config/chat.json");
    let auth_port_arg = auth_port.to_string();
    let auth_db_arg = auth_db.display().to_string();
    let relay = RelayProcess::start(&[
        "--auth-port",
        &auth_port_arg,
        "--auth-db",
        &auth_db_arg,
        "--app-config",
        config,
    ]);
    let deadline = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(("127.0.0.1", auth_port)).is_err() {
        assert!(
            Instant::now() < deadline,
            "auth port never opened. Log:\n{}",
            relay.log()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    Chat {
        relay,
        auth_port,
        _dir: dir,
    }
}

/// POST /auth/guest and return (token, user_id).
async fn guest(auth_port: u16, name: &str) -> (String, String) {
    let body = format!(r#"{{"name":"{name}"}}"#);
    let request = format!(
        "POST /auth/guest HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", auth_port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, json) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "guest login: {response}");
    let json: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
    (
        json["token"].as_str().unwrap().to_string(),
        json["user_id"].as_str().unwrap().to_string(),
    )
}

async fn connect(chat: &Chat, token: &str) -> Clasp {
    Clasp::builder(&chat.relay.url())
        .name("visibility-test")
        .token(token)
        .reconnect(false)
        .connect()
        .await
        .unwrap_or_else(|e| panic!("connect: {e}\n{}", chat.relay.log()))
}

async fn watch(client: &Clasp, pattern: &str) -> Seen {
    let seen: Seen = Arc::default();
    let sink = Arc::clone(&seen);
    client
        .subscribe(pattern, move |value, address| {
            sink.lock().unwrap().push((address.to_string(), value));
        })
        .await
        .unwrap();
    seen
}

async fn wait_for(seen: &Seen, address: &str, value: &Value, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if seen
            .lock()
            .unwrap()
            .iter()
            .any(|(a, v)| a == address && v == value)
        {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn room_meta(creator: &str) -> Value {
    let mut meta = HashMap::new();
    meta.insert("creatorId".to_string(), Value::String(creator.to_string()));
    meta.insert("name".to_string(), Value::String("ops".to_string()));
    meta.insert(
        "passwordHash".to_string(),
        Value::String("h4sh".to_string()),
    );
    meta.insert(
        "passwordSalt".to_string(),
        Value::String("s4lt".to_string()),
    );
    Value::Map(meta)
}

fn assert_redacted(value: &Value, how: &str) {
    let Value::Map(map) = value else {
        panic!("{how}: room meta is not a map: {value:?}");
    };
    assert_eq!(map.get("name"), Some(&Value::String("ops".into())), "{how}");
    // The salt stays visible so joiners can check a password; the hash
    // rooms published before 5.0 must not reach anyone.
    assert!(
        !map.contains_key("passwordHash"),
        "{how}: room password hash leaked: {value:?}"
    );
}

#[tokio::test]
async fn room_rules_hold_for_live_traffic() {
    let chat = start_chat_relay();
    let (alice_token, alice) = guest(chat.auth_port, "alice").await;
    let (bob_token, bob) = guest(chat.auth_port, "bob").await;
    let (carol_token, _) = guest(chat.auth_port, "carol").await;

    let alice_client = connect(&chat, &alice_token).await;
    let bob_client = connect(&chat, &bob_token).await;
    let bob_seen = watch(&bob_client, "/chat/room/**").await;
    let bob_profile_seen = watch(&bob_client, "/chat/user/*/profile").await;
    // SUBSCRIBE is not acknowledged. Bob's own writes coming back through
    // both subscriptions show the router has them, so what Alice sends
    // next reaches Bob live rather than in a snapshot.
    let bob_lobby = format!("/chat/room/lobby/presence/{bob}");
    bob_client.set(&bob_lobby, true).await.unwrap();
    bob_client
        .set(&format!("/chat/user/{bob}/profile"), "bob")
        .await
        .unwrap();
    wait_for(
        &bob_seen,
        &bob_lobby,
        &Value::Bool(true),
        "Bob's lobby presence",
    )
    .await;
    wait_for(
        &bob_profile_seen,
        &format!("/chat/user/{bob}/profile"),
        &Value::String("bob".into()),
        "Bob's own profile",
    )
    .await;

    // Alice makes a password room, joins it and talks in it. Bob has the
    // token scope to read every room but has not joined this one.
    let meta = "/chat/room/r1/meta";
    let messages = "/chat/room/r1/messages";
    let alice_here = format!("/chat/room/r1/presence/{alice}");
    alice_client.set(meta, room_meta(&alice)).await.unwrap();
    alice_client.set(&alice_here, true).await.unwrap();
    alice_client.set(messages, "members only").await.unwrap();
    alice_client
        .emit(messages, "members only event")
        .await
        .unwrap();
    alice_client
        .set(&format!("/chat/user/{alice}/profile"), "hello")
        .await
        .unwrap();

    // Presence is public, so it arrives, after everything Alice sent before.
    wait_for(
        &bob_seen,
        &alice_here,
        &Value::Bool(true),
        "Alice's presence",
    )
    .await;
    wait_for(
        &bob_profile_seen,
        &format!("/chat/user/{alice}/profile"),
        &Value::String("hello".into()),
        "Alice's public profile",
    )
    .await;
    {
        let seen = bob_seen.lock().unwrap();
        let metas: Vec<&Value> = seen
            .iter()
            .filter(|(a, _)| a == meta)
            .map(|(_, v)| v)
            .collect();
        assert_eq!(
            metas.len(),
            1,
            "Bob saw the room meta {} times",
            metas.len()
        );
        assert_redacted(metas[0], "live SET to a subscriber");
        assert!(
            !seen.iter().any(|(a, _)| a == messages),
            "Bob saw a room he has not joined: {seen:?}"
        );
    }

    // A late reader gets the same view from GET and from a snapshot.
    let carol_client = connect(&chat, &carol_token).await;
    let fetched = carol_client.get(meta).await.unwrap();
    assert_redacted(&fetched, "GET");
    let carol_seen = watch(&carol_client, "/chat/room/**").await;
    wait_for(
        &carol_seen,
        &alice_here,
        &Value::Bool(true),
        "snapshot presence",
    )
    .await;
    {
        let seen = carol_seen.lock().unwrap();
        assert!(
            !seen.iter().any(|(a, _)| a == messages),
            "snapshot: {seen:?}"
        );
        for (_, value) in seen.iter().filter(|(a, _)| a == meta) {
            assert_redacted(value, "snapshot");
        }
    }

    // Once Bob joins, he gets the room's messages: the rule is applied per
    // message, not fixed at subscribe time.
    bob_client
        .set(&format!("/chat/room/r1/presence/{bob}"), true)
        .await
        .unwrap();
    wait_for(
        &bob_seen,
        &format!("/chat/room/r1/presence/{bob}"),
        &Value::Bool(true),
        "Bob's own presence",
    )
    .await;
    alice_client.set(messages, "welcome bob").await.unwrap();
    wait_for(
        &bob_seen,
        messages,
        &Value::String("welcome bob".into()),
        "a message after joining",
    )
    .await;

    alice_client.close().await;
    bob_client.close().await;
    carol_client.close().await;
}

#[tokio::test]
async fn signing_keys_are_readable_by_other_users() {
    // The chat app signs messages and publishes the public key at
    // /chat/user/{id}/signingKey; other users fetch it to verify. Everything
    // else under /chat/user/{id} stays with its owner.
    let chat = start_chat_relay();
    let (alice_token, alice) = guest(chat.auth_port, "alice").await;
    let (bob_token, _) = guest(chat.auth_port, "bob").await;
    let alice_client = connect(&chat, &alice_token).await;
    let bob_client = connect(&chat, &bob_token).await;

    let key = format!("/chat/user/{alice}/signingKey");
    let friends = format!("/chat/user/{alice}/friends/carol");
    let bob_seen = watch(&bob_client, &key).await;
    alice_client.set(&key, "pubkey-jwk").await.unwrap();
    alice_client.set(&friends, true).await.unwrap();

    wait_for(
        &bob_seen,
        &key,
        &Value::String("pubkey-jwk".into()),
        "Alice's signing key, live",
    )
    .await;
    assert_eq!(
        bob_client.get(&key).await.unwrap(),
        Value::String("pubkey-jwk".into()),
        "GET of Alice's signing key"
    );
    assert!(
        !matches!(bob_client.get(&friends).await, Ok(Value::Bool(true))),
        "Bob read Alice's friend list"
    );

    alice_client.close().await;
    bob_client.close().await;
}
