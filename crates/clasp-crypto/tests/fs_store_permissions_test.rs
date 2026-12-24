//! The file key store holds group keys and pinned peer keys: only the
//! owner may read them. Files are created 0600 and their directories 0700.

#![cfg(all(unix, feature = "fs-store"))]

use clasp_crypto::types::{KeyData, TofuRecord};
use clasp_crypto::{FileSystemKeyStore, KeyStore};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[tokio::test]
async fn keys_are_readable_by_the_owner_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileSystemKeyStore::new(dir.path());
    store
        .save_group_key(
            "room",
            KeyData {
                key: serde_json::json!({"kty": "oct", "k": "dGVzdA"}),
                stored_at: 1,
            },
        )
        .await
        .unwrap();
    store
        .save_tofu_record(
            "peer",
            TofuRecord {
                fingerprint: "ab".into(),
                first_seen: 1,
            },
        )
        .await
        .unwrap();

    for sub in ["group-keys", "tofu"] {
        let sub = dir.path().join(sub);
        assert_eq!(mode(&sub), 0o700, "{}", sub.display());
        let files = files_under(&sub);
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(mode(&files[0]), 0o600, "{}", files[0].display());
    }
}

#[tokio::test]
async fn keys_an_older_version_left_open_are_closed_on_write() {
    let dir = tempfile::tempdir().unwrap();
    let keys = dir.path().join("group-keys");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o755)).unwrap();
    let store = FileSystemKeyStore::new(dir.path());
    let data = KeyData {
        key: serde_json::json!({"kty": "oct", "k": "dGVzdA"}),
        stored_at: 1,
    };
    store.save_group_key("room", data.clone()).await.unwrap();
    let file = files_under(&keys).pop().unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o755)).unwrap();

    store.save_group_key("room", data).await.unwrap();
    assert_eq!(mode(&keys), 0o700);
    assert_eq!(mode(&file), 0o600);
}
