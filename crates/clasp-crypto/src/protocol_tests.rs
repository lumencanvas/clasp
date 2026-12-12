//! Unit tests of the E2E session state machine.

use super::*;
use crate::storage::MemoryKeyStore;

fn test_config(store: Arc<dyn KeyStore>) -> E2ESessionConfig {
    E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    }
}

#[tokio::test]
async fn session_starts_without_key() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    assert!(!session.encrypted());
}

#[tokio::test]
async fn enable_encryption_creates_key() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();
    assert!(session.encrypted());
}

#[tokio::test]
async fn encrypt_decrypt_round_trip() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let envelope = session.encrypt("Hello, world!").unwrap();
    assert_eq!(envelope._e2e, 1);
    assert_eq!(envelope.v, 1);

    let decrypted = session.decrypt(&envelope).await.unwrap();
    assert_eq!(decrypted, "Hello, world!");
}

#[tokio::test]
async fn persists_and_loads_key() {
    let store = Arc::new(MemoryKeyStore::new());

    let mut session1 = E2ESession::new(test_config(store.clone()));
    session1.start().await.unwrap();
    session1.enable_encryption().await.unwrap();
    let envelope = session1.encrypt("hello").unwrap();

    let mut session2 = E2ESession::new(test_config(store));
    session2.start().await.unwrap();
    assert!(session2.encrypted());

    let decrypted = session2.decrypt(&envelope).await.unwrap();
    assert_eq!(decrypted, "hello");
}

#[tokio::test]
async fn key_exchange_between_peers() {
    let store_a = Arc::new(MemoryKeyStore::new());
    let store_b = Arc::new(MemoryKeyStore::new());

    let mut alice = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_a,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    alice.start().await.unwrap();
    let _alice_announcement = alice.enable_encryption().await.unwrap();

    let mut bob = E2ESession::new(E2ESessionConfig {
        identity_id: "bob".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_b,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    bob.start().await.unwrap();
    let bob_announcement = bob.request_group_key().unwrap().unwrap();

    let keyex = alice
        .handle_peer_pubkey("bob", &bob_announcement)
        .await
        .unwrap();
    assert!(keyex.is_some());

    bob.handle_key_exchange(&keyex.unwrap()).await.unwrap();
    assert!(bob.encrypted());

    let envelope = alice.encrypt("secret message").unwrap();
    let decrypted = bob.decrypt(&envelope).await.unwrap();
    assert_eq!(decrypted, "secret message");
}

#[tokio::test]
async fn rotate_key_invalidates_old_messages() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let old_envelope = session.encrypt("before rotation").unwrap();
    session.rotate_key().await.unwrap();

    let result = session.decrypt(&old_envelope).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn tofu_detects_key_change_and_accepts() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let store = Arc::new(MemoryKeyStore::new());
    let changed = Arc::new(AtomicBool::new(false));
    let changed_clone = changed.clone();

    let mut session = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store.clone(),
        on_key_change: Some(Arc::new(move |_peer, _old, _new| {
            changed_clone.store(true, Ordering::SeqCst);
            true // accept the key change
        })),
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    // First key from Bob — TOFU, trusted
    let bob_kp1 = primitives::generate_ecdh_key_pair();
    let ann1 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp1.public_key).unwrap(),
        timestamp: now_ms(),
    };
    session.handle_peer_pubkey("bob", &ann1).await.unwrap();
    assert!(!changed.load(Ordering::SeqCst));

    // Different key from Bob — should trigger change, accepted by callback
    let bob_kp2 = primitives::generate_ecdh_key_pair();
    let ann2 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp2.public_key).unwrap(),
        timestamp: now_ms(),
    };
    session.handle_peer_pubkey("bob", &ann2).await.unwrap();
    assert!(changed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn tofu_rejects_key_change_without_callback() {
    let store = Arc::new(MemoryKeyStore::new());

    // No onKeyChange callback — key changes should be rejected
    let mut session = E2ESession::new(test_config(store.clone()));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    // First key from Bob — TOFU, trusted
    let bob_kp1 = primitives::generate_ecdh_key_pair();
    let ann1 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp1.public_key).unwrap(),
        timestamp: now_ms(),
    };
    session.handle_peer_pubkey("bob", &ann1).await.unwrap();

    // Different key from Bob — should be rejected (no callback)
    let bob_kp2 = primitives::generate_ecdh_key_pair();
    let ann2 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp2.public_key).unwrap(),
        timestamp: now_ms(),
    };
    let result = session.handle_peer_pubkey("bob", &ann2).await;
    assert!(matches!(result, Err(CryptoError::TofuViolation(_))));
}

#[tokio::test]
async fn tofu_rejects_key_change_when_callback_returns_false() {
    let store = Arc::new(MemoryKeyStore::new());

    let mut session = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store.clone(),
        on_key_change: Some(Arc::new(|_peer, _old, _new| false)),
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let bob_kp1 = primitives::generate_ecdh_key_pair();
    let ann1 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp1.public_key).unwrap(),
        timestamp: now_ms(),
    };
    session.handle_peer_pubkey("bob", &ann1).await.unwrap();

    let bob_kp2 = primitives::generate_ecdh_key_pair();
    let ann2 = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp2.public_key).unwrap(),
        timestamp: now_ms(),
    };
    let result = session.handle_peer_pubkey("bob", &ann2).await;
    assert!(matches!(result, Err(CryptoError::TofuViolation(_))));
}

#[tokio::test]
async fn tofu_stores_records_without_callback() {
    let store = Arc::new(MemoryKeyStore::new());

    // No onKeyChange callback
    let mut session = E2ESession::new(test_config(store.clone()));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let bob_kp = primitives::generate_ecdh_key_pair();
    let ann = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp.public_key).unwrap(),
        timestamp: now_ms(),
    };
    session.handle_peer_pubkey("bob", &ann).await.unwrap();

    // TOFU record should be stored even without callback
    let record = store.load_tofu_record("/test/room/1:bob").await.unwrap();
    assert!(record.is_some());
}

#[tokio::test]
async fn empty_from_id_rejected() {
    let store_a = Arc::new(MemoryKeyStore::new());
    let store_b = Arc::new(MemoryKeyStore::new());

    let mut alice = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_a,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    alice.start().await.unwrap();

    let mut bob = E2ESession::new(E2ESessionConfig {
        identity_id: "bob".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_b,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    bob.start().await.unwrap();
    bob.enable_encryption().await.unwrap();
    let bob_announcement = bob.request_group_key().unwrap();

    // Craft a message with empty from_id
    let msg = KeyExchangeMessage {
        from_id: String::new(),
        encrypted_key: "AAAA".to_string(),
        iv: "BBBB".to_string(),
        sender_public_key: serde_json::json!({}),
    };
    let result = alice.handle_key_exchange(&msg).await;
    assert!(matches!(result, Err(CryptoError::InvalidKey(_))));

    // Suppress unused variable warning
    drop(bob_announcement);
}

#[tokio::test]
async fn encrypt_after_destroy_fails() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();
    session.destroy();

    let result = session.encrypt("test");
    assert!(matches!(result, Err(CryptoError::SessionDestroyed)));
}

#[tokio::test]
async fn decrypt_after_destroy_fails() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();
    let envelope = session.encrypt("test").unwrap();
    session.destroy();

    let result = session.decrypt(&envelope).await;
    assert!(matches!(result, Err(CryptoError::SessionDestroyed)));
}

#[tokio::test]
async fn handle_peer_pubkey_after_destroy_fails() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();
    session.destroy();

    let bob_kp = primitives::generate_ecdh_key_pair();
    let ann = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp.public_key).unwrap(),
        timestamp: now_ms(),
    };
    let result = session.handle_peer_pubkey("bob", &ann).await;
    assert!(matches!(result, Err(CryptoError::SessionDestroyed)));
}

#[tokio::test]
async fn handle_key_exchange_after_destroy_fails() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.destroy();

    let msg = KeyExchangeMessage {
        from_id: "bob".to_string(),
        encrypted_key: "AAAA".to_string(),
        iv: "BBBB".to_string(),
        sender_public_key: serde_json::json!({}),
    };
    let result = session.handle_key_exchange(&msg).await;
    assert!(matches!(result, Err(CryptoError::SessionDestroyed)));
}

#[tokio::test]
async fn decrypt_rejects_unknown_envelope_version() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let envelope = E2EEnvelope {
        _e2e: 1,
        ct: "AAAA".to_string(),
        iv: "BBBB".to_string(),
        v: 2,
    };
    let result = session.decrypt(&envelope).await;
    assert!(matches!(result, Err(CryptoError::DecryptionFailed(_))));
}

#[tokio::test]
async fn should_rotate_returns_false_without_interval() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();
    assert!(!session.should_rotate());
}

#[tokio::test]
async fn rotation_tracks_count_and_timestamp() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(test_config(store));
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    assert_eq!(session.rotation_count(), 0);
    assert!(session.last_rotation().is_some()); // set by enable_encryption

    session.rotate_key().await.unwrap();
    assert_eq!(session.rotation_count(), 1);

    session.rotate_key().await.unwrap();
    assert_eq!(session.rotation_count(), 2);
}

#[tokio::test]
async fn maybe_rotate_triggers_when_due() {
    use std::sync::atomic::{AtomicU32, Ordering};

    let store = Arc::new(MemoryKeyStore::new());
    let rotation_cb_count = Arc::new(AtomicU32::new(0));
    let cb_clone = rotation_cb_count.clone();

    let mut session = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store,
        on_key_change: None,
        password_hash: None,
        rotation_interval: Some(Duration::from_secs(60)),
        on_rotation: Some(Arc::new(move || {
            cb_clone.fetch_add(1, Ordering::SeqCst);
        })),
        max_announcement_age: None,
    });
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    // Not due yet (just created)
    let result = session.maybe_rotate().await.unwrap();
    assert!(result.is_none());

    // Force last_rotation to the past
    session.last_rotation = Some(now_ms() - 120_000);
    let result = session.maybe_rotate().await.unwrap();
    assert!(result.is_some());
    assert_eq!(rotation_cb_count.load(Ordering::SeqCst), 1);
    assert_eq!(session.rotation_count(), 1);
}

#[tokio::test]
async fn timestamp_validation_rejects_old_announcement() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: Some(Duration::from_secs(300)),
    });
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let bob_kp = primitives::generate_ecdh_key_pair();
    let old_announcement = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp.public_key).unwrap(),
        timestamp: now_ms() - 600_000, // 10 min ago
    };
    let result = session.handle_peer_pubkey("bob", &old_announcement).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("too old"));
}

#[tokio::test]
async fn timestamp_validation_rejects_future_announcement() {
    let store = Arc::new(MemoryKeyStore::new());
    let mut session = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: Some(Duration::from_secs(300)),
    });
    session.start().await.unwrap();
    session.enable_encryption().await.unwrap();

    let bob_kp = primitives::generate_ecdh_key_pair();
    let future_announcement = PublicKeyAnnouncement {
        public_key: primitives::public_key_to_jwk(&bob_kp.public_key).unwrap(),
        timestamp: now_ms() + 60_000, // 1 min in future
    };
    let result = session
        .handle_peer_pubkey("bob", &future_announcement)
        .await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("future"));
}

#[tokio::test]
async fn replay_protection_rejects_duplicate_key_exchange() {
    let store_a = Arc::new(MemoryKeyStore::new());
    let store_b = Arc::new(MemoryKeyStore::new());

    // Alice has the group key
    let mut alice = E2ESession::new(E2ESessionConfig {
        identity_id: "alice".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_a,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    alice.start().await.unwrap();
    alice.enable_encryption().await.unwrap();

    // Bob requests the key
    let mut bob = E2ESession::new(E2ESessionConfig {
        identity_id: "bob".to_string(),
        base_path: "/test/room/1".to_string(),
        store: store_b,
        on_key_change: None,
        password_hash: None,
        rotation_interval: None,
        on_rotation: None,
        max_announcement_age: None,
    });
    bob.start().await.unwrap();
    let bob_announcement = bob.request_group_key().unwrap().unwrap();

    // Alice distributes key to Bob
    let keyex = alice
        .handle_peer_pubkey("bob", &bob_announcement)
        .await
        .unwrap()
        .unwrap();

    // First receive should succeed
    bob.handle_key_exchange(&keyex).await.unwrap();

    // Replay of the same message should fail
    let result = bob.handle_key_exchange(&keyex).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("replayed"));
}

#[tokio::test]
async fn persisted_key_restores_last_rotation() {
    let store = Arc::new(MemoryKeyStore::new());

    let mut session1 = E2ESession::new(test_config(store.clone()));
    session1.start().await.unwrap();
    session1.enable_encryption().await.unwrap();
    let rotation_ts = session1.last_rotation().unwrap();
    assert!(rotation_ts > 0);

    let mut session2 = E2ESession::new(test_config(store));
    session2.start().await.unwrap();
    assert_eq!(session2.last_rotation(), Some(rotation_ts));
}
