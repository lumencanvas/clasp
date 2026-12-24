use super::*;

#[test]
fn default_pod_id_is_a_fresh_uuid_per_router() {
    let a = Router::default();
    let b = Router::default();
    assert_ne!(a.pod_id(), b.pod_id(), "each incarnation gets its own id");
    assert!(
        uuid::Uuid::parse_str(a.pod_id()).is_ok(),
        "default pod id should be a UUID, got {}",
        a.pod_id()
    );
}

#[test]
fn with_pod_id_overrides_the_default() {
    let router = Router::default().with_pod_id("pod-7");
    assert_eq!(router.pod_id(), "pod-7");
}

#[test]
fn internal_clones_share_the_pod_id() {
    let router = Router::default();
    assert_eq!(router.clone_internal().pod_id(), router.pod_id());
    let named = Router::default().with_pod_id(String::from("pod-x"));
    assert_eq!(named.clone_internal().pod_id(), "pod-x");
}
