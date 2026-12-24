use super::*;
use crate::entity::{EntityKeypair, EntityType};

fn create_test_entity(name: &str) -> Entity {
    let keypair = EntityKeypair::generate().unwrap();
    let mut entity = keypair.to_entity(EntityType::Device, name.to_string());
    entity.tags = vec!["test".to_string()];
    entity.namespaces = vec!["/test".to_string()];
    entity.scopes = vec!["admin:/**".to_string()];
    entity
}

#[tokio::test]
async fn test_sqlite_create_get() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");

    store.create(&entity).await.unwrap();

    let found = store.get(&entity.id).await.unwrap();
    assert!(found.is_some());
    let found = found.unwrap();
    assert_eq!(found.name, "test-device");
    assert_eq!(found.entity_type, EntityType::Device);
    assert!(found.is_active());
}

#[tokio::test]
async fn test_sqlite_duplicate() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");

    store.create(&entity).await.unwrap();
    assert!(store.create(&entity).await.is_err());
}

#[tokio::test]
async fn test_sqlite_find_by_key() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");
    let key = entity.public_key.clone();

    store.create(&entity).await.unwrap();

    let found = store.find_by_public_key(&key).await.unwrap();
    assert!(found.is_some());
}

#[tokio::test]
async fn test_sqlite_find_by_tag() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");
    store.create(&entity).await.unwrap();

    let found = store.find_by_tag("test").await.unwrap();
    assert_eq!(found.len(), 1);

    let found = store.find_by_tag("other").await.unwrap();
    assert!(found.is_empty());
}

#[tokio::test]
async fn test_sqlite_update_status() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");
    let id = entity.id.clone();

    store.create(&entity).await.unwrap();
    store
        .update_status(&id, EntityStatus::Revoked)
        .await
        .unwrap();

    let found = store.get(&id).await.unwrap().unwrap();
    assert_eq!(found.status, EntityStatus::Revoked);
}

#[tokio::test]
async fn test_sqlite_delete() {
    let store = SqliteEntityStore::in_memory().unwrap();
    let entity = create_test_entity("test-device");
    let id = entity.id.clone();

    store.create(&entity).await.unwrap();
    assert!(store.delete(&id).await.unwrap());
    assert!(store.get(&id).await.unwrap().is_none());
}

#[tokio::test]
async fn test_sqlite_list_count() {
    let store = SqliteEntityStore::in_memory().unwrap();

    for i in 0..5 {
        let entity = create_test_entity(&format!("device-{}", i));
        store.create(&entity).await.unwrap();
    }

    assert_eq!(store.count().await.unwrap(), 5);

    let page = store.list(0, 3).await.unwrap();
    assert_eq!(page.len(), 3);
}

/// SQLite runs on the blocking pool: a query waiting on the database holds
/// up no other task, even on a single-threaded runtime (it used to lock and
/// query on the async worker).
#[tokio::test(flavor = "current_thread")]
async fn a_busy_database_holds_up_no_other_task() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let store = Arc::new(SqliteEntityStore::in_memory().unwrap());
    let conn = Arc::clone(&store.conn);
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _busy = conn.lock().unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
    });
    locked_rx.recv().unwrap();

    let querying = Arc::clone(&store);
    let query = tokio::spawn(async move { querying.count().await });
    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "a timer waited {:?} behind the database",
        start.elapsed()
    );
    assert_eq!(query.await.unwrap().unwrap(), 0);
    holder.join().unwrap();
}
