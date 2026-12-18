//! Tests for the bus health the metrics sampler reads.

use super::*;
use async_trait::async_trait;
use clasp_bus::{BusHealth, LocalSignalBus};

/// A cross-pod bus that reports fixed counts.
struct CountingBus;

#[async_trait]
impl SignalBus for CountingBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> BusResult<()> {
        Ok(())
    }
    async fn subscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }
    async fn unsubscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
    fn health(&self) -> BusHealth {
        BusHealth {
            connected: false,
            reconnects: 2,
            slow_consumer_events: 7,
            dropped_publishes: 3,
            stale_publishes: 5,
        }
    }
}

#[test]
fn the_in_process_bus_has_no_health_to_report() {
    let interest = BusInterest::new(Arc::new(LocalSignalBus::new()));
    assert_eq!(interest.health(), None);
}

#[tokio::test]
async fn health_carries_the_bus_counts_and_the_subjects_held() {
    let interest = BusInterest::new(Arc::new(CountingBus));
    let expected = BusHealth {
        connected: false,
        reconnects: 2,
        slow_consumer_events: 7,
        dropped_publishes: 3,
        stale_publishes: 5,
    };
    assert_eq!(interest.health(), Some((expected, 0)));

    interest.add(&"a".to_string(), 1, "/room/**").await;
    interest.add(&"b".to_string(), 1, "/room/**").await;
    interest.add(&"b".to_string(), 2, "/lights/*").await;
    interest.settled().await;
    assert_eq!(interest.health().map(|(_, subjects)| subjects), Some(2));

    interest.remove_session(&"b".to_string()).await;
    interest.settled().await;
    assert_eq!(interest.health().map(|(_, subjects)| subjects), Some(1));
}

#[test]
fn the_default_health_is_connected_with_the_reconnect_count() {
    let health = LocalSignalBus::new().health();
    assert!(health.connected);
    assert_eq!(health.reconnects, 0);
    assert_eq!(health.slow_consumer_events + health.dropped_publishes, 0);
}
