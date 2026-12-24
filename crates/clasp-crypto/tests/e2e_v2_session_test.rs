//! Trust rules of the E2E session, wire v2: signed and addressed key
//! exchange, no group key replacement from strangers, rotations that do
//! reach members, envelopes bound to address and sender, and a password
//! gate that never publishes the password hash.

use std::sync::Arc;

use clasp_crypto::{E2ESession, E2ESessionConfig, KeyStore, MemoryKeyStore};

const ROOM: &str = "/rooms/r1";
const MSG: &str = "/rooms/r1/msg";

fn config(id: &str, store: Arc<dyn KeyStore>, password: Option<&str>) -> E2ESessionConfig {
    E2ESessionConfig {
        identity_id: id.to_string(),
        base_path: ROOM.to_string(),
        store,
        on_key_change: None,
        password_hash: password.map(str::to_string),
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    }
}

async fn session(id: &str, password: Option<&str>) -> E2ESession {
    let mut s = E2ESession::new(config(id, Arc::new(MemoryKeyStore::new()), password));
    s.start().await.unwrap();
    s
}

/// Alice holds the key; `peer` asks for it and gets it.
async fn join(alice: &mut E2ESession, peer: &mut E2ESession, peer_id: &str) {
    let ann = peer.request_group_key().await.unwrap().unwrap();
    let keyex = alice
        .handle_peer_pubkey(peer_id, &ann)
        .await
        .unwrap()
        .unwrap();
    peer.handle_key_exchange(&keyex).await.unwrap();
}

async fn room() -> (E2ESession, E2ESession) {
    let mut alice = session("alice", None).await;
    alice.enable_encryption().await.unwrap();
    let mut bob = session("bob", None).await;
    join(&mut alice, &mut bob, "bob").await;
    (alice, bob)
}

async fn reads(reader: &mut E2ESession, writer: &E2ESession, text: &str) -> bool {
    let env = writer.encrypt(MSG, text).unwrap();
    reader.decrypt(MSG, &env).await.ok().as_deref() == Some(text)
}

#[tokio::test]
async fn members_exchange_a_key_and_read_each_other() {
    let (mut alice, mut bob) = room().await;
    assert!(reads(&mut bob, &alice, "hi bob").await);
    assert!(reads(&mut alice, &bob, "hi alice").await);
}

#[tokio::test]
async fn a_tampered_key_exchange_is_refused() {
    let mut alice = session("alice", None).await;
    alice.enable_encryption().await.unwrap();
    let mut bob = session("bob", None).await;
    let ann = bob.request_group_key().await.unwrap().unwrap();
    let keyex = alice
        .handle_peer_pubkey("bob", &ann)
        .await
        .unwrap()
        .unwrap();

    let mut claims_carol = keyex.clone();
    claims_carol.from_id = "carol".into();
    let mut later = keyex.clone();
    later.timestamp += 1;
    let mut other_ecdh = keyex.clone();
    other_ecdh.sender_public_key = ann.public_key.clone();
    for bad in [claims_carol, later, other_ecdh] {
        assert!(bob.handle_key_exchange(&bad).await.is_err());
    }
    assert!(!bob.encrypted());
    bob.handle_key_exchange(&keyex).await.unwrap();
    assert!(bob.encrypted());
}

#[tokio::test]
async fn a_key_exchange_for_someone_else_is_refused() {
    let mut alice = session("alice", None).await;
    alice.enable_encryption().await.unwrap();
    let mut bob = session("bob", None).await;
    let mut carol = session("carol", None).await;
    let ann = bob.request_group_key().await.unwrap().unwrap();
    let for_bob = alice
        .handle_peer_pubkey("bob", &ann)
        .await
        .unwrap()
        .unwrap();
    assert!(carol.handle_key_exchange(&for_bob).await.is_err());
    assert!(!carol.encrypted());
}

#[tokio::test]
async fn a_stranger_cannot_replace_the_group_key() {
    let mut alice = session("alice", None).await;
    alice.enable_encryption().await.unwrap();
    let mut bob = session("bob", None).await;
    let bob_ann = bob.request_group_key().await.unwrap().unwrap();
    let keyex = alice
        .handle_peer_pubkey("bob", &bob_ann)
        .await
        .unwrap()
        .unwrap();
    bob.handle_key_exchange(&keyex).await.unwrap();

    // Mallory makes a key of her own and seals it for Bob's ECDH key.
    let mut mallory = session("mallory", None).await;
    mallory.enable_encryption().await.unwrap();
    let forged = mallory
        .handle_peer_pubkey("bob", &bob_ann)
        .await
        .unwrap()
        .unwrap();
    assert!(bob.handle_key_exchange(&forged).await.is_err());
    // Again, newer: a refused message must not make the next one pass.
    let (_, again) = mallory.rotate_key().await.unwrap().remove(0);
    assert!(bob.handle_key_exchange(&again).await.is_err());

    assert!(reads(&mut bob, &alice, "still alice's key").await);
    assert!(reads(&mut alice, &bob, "and back").await);
}

#[tokio::test]
async fn a_rotation_from_a_member_reaches_the_others() {
    let (mut alice, mut bob) = room().await;
    let messages = alice.rotate_key().await.unwrap();
    assert_eq!(messages.len(), 1);
    let (to, msg) = &messages[0];
    assert_eq!(to, "bob");
    bob.handle_key_exchange(msg).await.unwrap();
    assert!(reads(&mut bob, &alice, "after rotation").await);
}

#[tokio::test]
async fn an_older_key_does_not_replace_a_newer_one() {
    let (mut alice, mut bob) = room().await;
    let first = alice.rotate_key().await.unwrap().remove(0).1;
    let second = alice.rotate_key().await.unwrap().remove(0).1;
    bob.handle_key_exchange(&second).await.unwrap();
    assert!(bob.handle_key_exchange(&first).await.is_err());
    assert!(reads(&mut bob, &alice, "newest key").await);
}

#[tokio::test]
async fn an_envelope_moved_or_reattributed_does_not_decrypt() {
    let (alice, mut bob) = room().await;
    let env = alice.encrypt(MSG, "for /msg from alice").unwrap();
    assert!(bob.decrypt("/rooms/r1/other", &env).await.is_err());
    let mut from_carol = env.clone();
    from_carol.from = "carol".into();
    assert!(bob.decrypt(MSG, &from_carol).await.is_err());
    assert_eq!(bob.decrypt(MSG, &env).await.unwrap(), "for /msg from alice");
}

#[tokio::test]
async fn a_version_1_envelope_is_refused() {
    let (alice, mut bob) = room().await;
    let mut env = alice.encrypt(MSG, "x").unwrap();
    env.v = 1;
    assert!(bob.decrypt(MSG, &env).await.is_err());
}

#[tokio::test]
async fn the_identity_key_survives_a_restart() {
    let store: Arc<dyn KeyStore> = Arc::new(MemoryKeyStore::new());
    let mut first = E2ESession::new(config("bob", store.clone(), None));
    first.start().await.unwrap();
    let fp = first.identity_fingerprint().unwrap();
    drop(first);
    let mut again = E2ESession::new(config("bob", store, None));
    again.start().await.unwrap();
    assert_eq!(again.identity_fingerprint().unwrap(), fp);

    // So a peer that pinned bob before the restart still accepts him.
    let mut alice = session("alice", None).await;
    alice.enable_encryption().await.unwrap();
    let ann = again.request_group_key().await.unwrap().unwrap();
    assert!(alice.handle_peer_pubkey("bob", &ann).await.is_ok());
}

#[tokio::test]
async fn a_password_room_gives_the_key_only_to_those_who_know_it() {
    let mut alice = session("alice", Some("pw")).await;
    alice.enable_encryption().await.unwrap();

    let mut wrong = session("mallory", Some("guess")).await;
    let ann = wrong.request_group_key().await.unwrap().unwrap();
    assert!(alice.handle_peer_pubkey("mallory", &ann).await.is_err());

    let mut none = session("eve", None).await;
    let ann = none.request_group_key().await.unwrap().unwrap();
    assert!(ann.proof.is_none());
    assert!(alice.handle_peer_pubkey("eve", &ann).await.is_err());

    let mut bob = session("bob", Some("pw")).await;
    join(&mut alice, &mut bob, "bob").await;
    assert!(reads(&mut bob, &alice, "gated").await);
}

#[tokio::test]
async fn a_copied_password_proof_does_not_pass_for_another_announcement() {
    let mut alice = session("alice", Some("pw")).await;
    alice.enable_encryption().await.unwrap();
    let mut bob = session("bob", Some("pw")).await;
    let bobs = bob.request_group_key().await.unwrap().unwrap();

    // Mallory announces her own ECDH key with Bob's proof, signed by her.
    let mut mallory = session("bob", Some("anything")).await;
    let mut hers = mallory.request_group_key().await.unwrap().unwrap();
    hers.proof = bobs.proof.clone();
    assert!(alice.handle_peer_pubkey("bob", &hers).await.is_err());
}

#[tokio::test]
async fn a_password_room_takes_a_key_only_from_those_who_know_it() {
    // Mallory, without the password, offers gated Bob a key of her own.
    let mut mallory = session("mallory", None).await;
    mallory.enable_encryption().await.unwrap();
    let mut bob = session("bob", Some("pw")).await;
    let ann = bob.request_group_key().await.unwrap().unwrap();
    let offer = mallory
        .handle_peer_pubkey("bob", &ann)
        .await
        .unwrap()
        .unwrap();
    assert!(offer.proof.is_none());
    assert!(bob.handle_key_exchange(&offer).await.is_err());
    assert!(!bob.encrypted());
}
