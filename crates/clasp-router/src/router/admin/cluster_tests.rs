use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{Router, RouterConfig};

#[tokio::test]
async fn a_router_on_its_own_has_no_bus() {
    let router = Router::new(RouterConfig::default());
    let view = router.admin().cluster();
    assert_eq!(view.pod_id, router.pod_id);
    assert!(view.bus.is_none());
    assert!(router.admin().federation_peers().is_empty());
}

#[tokio::test]
async fn a_pod_on_a_bus_lists_the_pods_it_hears() {
    let (_tx, inbound) = tokio::sync::mpsc::channel(1);
    let router = Router::new(RouterConfig::default())
        .with_signal_bus(Arc::new(crate::test_fakes::ActiveBus), inbound);
    let now = Instant::now();
    let liveness = router.bus_interest.liveness();
    liveness.heard("pod-b", now - Duration::from_secs(1));
    liveness.heard("pod-c", now - Duration::from_secs(60));

    let bus = router.admin().cluster().bus.expect("a bus");
    assert!(bus.connected);
    let pods: Vec<_> = bus
        .pods
        .iter()
        .map(|p| (p.pod_id.as_str(), p.alive))
        .collect();
    assert_eq!(pods, [("pod-b", true), ("pod-c", false)]);
}

#[cfg(feature = "federation")]
#[tokio::test]
async fn federation_peers_are_listed_with_their_namespaces() {
    let router = Router::new(RouterConfig::default());
    let leaf = crate::session::Session::stub_federation("site-a");
    leaf.set_federation_router_id("site-a".into());
    leaf.set_federation_namespaces(vec!["/site-a/**".into()]);
    let id = leaf.id.clone();
    router.sessions.insert(id.clone(), Arc::new(leaf));
    let plain = crate::session::Session::stub(None);
    router.sessions.insert(plain.id.clone(), Arc::new(plain));

    let peers = router.admin().federation_peers();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].session_id, id);
    assert_eq!(peers[0].router_id.as_deref(), Some("site-a"));
    assert_eq!(peers[0].namespaces, ["/site-a/**"]);
}
