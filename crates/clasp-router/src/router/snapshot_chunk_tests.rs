//! A SNAPSHOT of any size reaches the subscriber whole, in frames the codec
//! can encode (at most `MAX_PAYLOAD_SIZE` bytes each).

use super::session_lifecycle_tests::{eventually, Peer};
use super::*;
use crate::state::RouterStateConfig;
use clasp_core::{SubscribeMessage, Value};

/// The params `peer` receives in SNAPSHOTs after subscribing to `pattern`.
async fn snapshot_of(router: &Router, pattern: &str) -> Vec<String> {
    let peer = Peer::connect_with_token(router, None).await;
    // Leave out the snapshot sent with the handshake.
    peer.sent.lock().clear();
    peer.send(Message::Subscribe(SubscribeMessage {
        id: 1,
        pattern: pattern.to_string(),
        types: vec![],
        options: None,
    }))
    .await;
    peer.send(Message::Ping).await;
    assert!(eventually(|| peer.sent.lock().iter().any(|m| matches!(m, Message::Pong))).await);
    let sent = peer.sent.lock();
    sent.iter()
        .filter_map(|m| match m {
            Message::Snapshot(snapshot) => Some(snapshot.params.iter()),
            _ => None,
        })
        .flatten()
        .map(|param| param.address.clone())
        .collect()
}

fn router_holding(count: usize, value_bytes: usize) -> Router {
    let router = Router::new(RouterConfig {
        state_config: RouterStateConfig::unlimited(),
        ..RouterConfig::default()
    });
    let value = Value::String("v".repeat(value_bytes));
    for i in 0..count {
        router
            .state()
            .set(
                &format!("/big/{i}"),
                value.clone(),
                &"writer".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();
    }
    router
}

#[tokio::test]
async fn many_params_of_moderate_size_all_arrive() {
    // 800 params of this size were one frame of about 160 KB, which the
    // codec refuses: the whole chunk was dropped.
    let router = router_holding(2000, 150);
    assert_eq!(snapshot_of(&router, "/big/**").await.len(), 2000);
}

#[tokio::test]
async fn params_near_the_frame_limit_each_arrive() {
    let router = router_holding(5, 40_000);
    assert_eq!(snapshot_of(&router, "/big/**").await.len(), 5);
}
