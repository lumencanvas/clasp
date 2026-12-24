use super::super::{EvictionStrategy, StateStore, StateStoreConfig, UpdateError};
use super::namespace;
use crate::Value;

fn store(max_params: Option<usize>, max_bytes: Option<usize>) -> StateStore {
    StateStore::with_config(StateStoreConfig {
        max_params,
        max_bytes,
        ..StateStoreConfig::unlimited()
    })
}

fn put(store: &mut StateStore, address: &str, bytes: usize) -> Result<u64, UpdateError> {
    store.set(
        address,
        Value::String("v".repeat(bytes)),
        "writer",
        None,
        false,
        false,
        None,
    )
}

fn held_in(store: &StateStore, ns: &str) -> usize {
    store
        .params
        .keys()
        .filter(|address| namespace(address) == ns)
        .count()
}

#[test]
fn namespace_is_the_first_segment() {
    assert_eq!(namespace("/chat/room/1"), "/chat");
    assert_eq!(namespace("/chat"), "/chat");
    assert_eq!(namespace("chat/room"), "chat");
    assert_eq!(namespace("/"), "/");
}

#[test]
fn bytes_follow_every_change_and_return_to_zero() {
    let mut store = store(None, None);
    put(&mut store, "/a/1", 10).unwrap();
    let one = store.bytes();
    assert!(one > 10);
    put(&mut store, "/a/1", 1000).unwrap();
    assert_eq!(store.bytes(), one + 990);
    put(&mut store, "/b/1", 10).unwrap();
    store.remove("/a/1");
    assert_eq!(store.bytes(), one);
    store.clear();
    assert_eq!(store.bytes(), 0);

    put(&mut store, "/a/1", 10).unwrap();
    assert_eq!(store.cleanup_stale(std::time::Duration::ZERO), 1);
    assert_eq!(store.bytes(), 0);
}

#[test]
fn a_flood_of_new_params_evicts_the_flooders_own() {
    let mut store = store(Some(10), None);
    for i in 0..3 {
        put(&mut store, &format!("/chat/{i}"), 10).unwrap();
    }
    for i in 0..50 {
        put(&mut store, &format!("/x/{i}"), 100).unwrap();
    }
    assert_eq!(store.len(), 10);
    assert_eq!(held_in(&store, "/chat"), 3);
    assert_eq!(held_in(&store, "/x"), 7);
}

#[test]
fn large_values_are_held_to_the_byte_limit_from_the_largest_namespace() {
    let mut store = store(None, Some(50_000));
    for i in 0..3 {
        put(&mut store, &format!("/chat/{i}"), 100).unwrap();
    }
    for i in 0..40 {
        put(&mut store, &format!("/x/{i}"), 10_000).unwrap();
    }
    assert!(store.bytes() <= 50_000, "{} bytes held", store.bytes());
    assert_eq!(held_in(&store, "/chat"), 3);
    assert!(held_in(&store, "/x") >= 3);
}

#[test]
fn an_update_that_grows_evicts_others_but_never_itself() {
    let mut store = store(None, Some(20_000));
    put(&mut store, "/x/keep", 100).unwrap();
    for i in 0..5 {
        put(&mut store, &format!("/x/{i}"), 2_000).unwrap();
    }
    put(&mut store, "/x/keep", 15_000).unwrap();
    assert!(store.bytes() <= 20_000);
    assert_eq!(
        store.get_value("/x/keep"),
        Some(&Value::String("v".repeat(15_000)))
    );
}

#[test]
fn a_value_past_the_byte_limit_or_a_full_reject_new_store_is_refused() {
    let mut store = store(None, Some(5_000));
    assert!(matches!(
        put(&mut store, "/x/big", 10_000),
        Err(UpdateError::AtCapacity)
    ));
    assert_eq!(store.len(), 0);
    assert_eq!(store.bytes(), 0);

    let mut full = StateStore::with_config(StateStoreConfig {
        max_params: Some(1),
        eviction: EvictionStrategy::RejectNew,
        ..StateStoreConfig::unlimited()
    });
    put(&mut full, "/a/1", 1).unwrap();
    assert!(matches!(
        put(&mut full, "/a/2", 1),
        Err(UpdateError::AtCapacity)
    ));
    put(&mut full, "/a/1", 2).unwrap();
}
