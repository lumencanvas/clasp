//! Fakes shared by the crate's unit tests.

use bytes::Bytes;

/// A bus that is not local, so the router treats it as a real cross-pod
/// bus (tracks interest, publishes, refuses an in-memory event log). It
/// drops what is published; a test feeds the inbound channel by hand.
pub(crate) struct ActiveBus;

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
