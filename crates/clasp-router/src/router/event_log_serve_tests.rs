//! The event log checks on the `serve_all` path.

use super::*;
use bytes::Bytes;
use tokio::sync::mpsc;

/// A bus that is not local, so the router counts as in a cluster.
struct ActiveBus;

#[async_trait::async_trait]
impl clasp_bus::SignalBus for ActiveBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    async fn subscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    async fn unsubscribe(&self, _subject: &str) -> clasp_bus::BusResult<()> {
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
}

/// A pod serving only OSC is refused an in-memory event log in a cluster,
/// as a WebSocket one is: its cursors would mean nothing on another pod.
#[tokio::test]
async fn serve_all_refuses_an_in_memory_event_log_in_a_cluster_without_websocket() {
    let (_tx, rx) = mpsc::channel(8);
    let log = crate::event_log::EventLog::new(crate::event_log::ReplayConfig {
        patterns: vec!["/chat/**".to_string()],
        ..Default::default()
    })
    .unwrap();
    let router = Router::new(RouterConfig::default())
        .with_event_log(Arc::new(log))
        .with_signal_bus(Arc::new(ActiveBus), rx);
    #[allow(clippy::needless_update)]
    let config = MultiProtocolConfig {
        websocket_addr: None,
        osc: Some(crate::adapters::OscServerConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    // A router that accepted the configuration would serve forever.
    let err = tokio::time::timeout(Duration::from_secs(5), router.serve_all(config))
        .await
        .expect("serve_all must refuse an in-memory event log in a cluster")
        .unwrap_err();
    assert!(err.to_string().contains("event log"), "{err}");
}
