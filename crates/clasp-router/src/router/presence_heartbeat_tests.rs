use super::presence_heartbeat::presence_heartbeat_pass;
use super::*;
use bytes::Bytes;
use clasp_presence::{InMemoryPresence, PresenceError, PresenceResult, PresenceStore};

struct NullSender;

#[async_trait::async_trait]
impl TransportSender for NullSender {
    async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

/// A store whose heartbeat races a teardown and then fails. While the
/// heartbeat is in flight the victim session leaves the map and
/// unregisters, as the connection teardown does; the heartbeat then
/// re-creates the absent entry, as a real one does, and the call reports
/// an error anyway (a reply that missed its deadline, or a later chunk
/// that failed).
struct TornHeartbeat {
    inner: Arc<InMemoryPresence>,
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    victim: String,
}

#[async_trait::async_trait]
impl PresenceStore for TornHeartbeat {
    async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>> {
        self.inner.register(session_id, pod_id).await
    }
    async fn heartbeat(&self, session_ids: &[String], pod_id: &str) -> PresenceResult<Vec<String>> {
        self.sessions.remove(&self.victim);
        self.inner.unregister(&self.victim, pod_id).await?;
        self.inner.heartbeat(session_ids, pod_id).await?;
        Err(PresenceError::Timeout("reply missed its deadline".into()))
    }
    async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool> {
        self.inner.unregister(session_id, pod_id).await
    }
    async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
        self.inner.find_pod(session_id).await
    }
}

#[tokio::test]
async fn failed_heartbeat_still_removes_an_entry_it_recreated_for_a_closed_session() {
    let inner = Arc::new(InMemoryPresence::new(Duration::from_secs(30)));
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    let session = Arc::new(Session::new(Arc::new(NullSender), "victim".into(), vec![]));
    session.track_presence();
    let victim = session.id.clone();
    sessions.insert(victim.clone(), session);
    inner.register(&victim, "A").await.unwrap();

    let store = TornHeartbeat {
        inner: Arc::clone(&inner),
        sessions: Arc::clone(&sessions),
        victim: victim.clone(),
    };
    let presence = SessionPresence::new(Arc::new(store), "A");
    let bus = crate::bus_interest::BusInterest::new(Arc::new(clasp_bus::LocalSignalBus));
    let mut failing = false;

    let state = RouterState::new();
    let holdings = SessionHoldings {
        sessions: &sessions,
        subscriptions: &SubscriptionManager::new(),
        bus_interest: &bus,
        p2p_capabilities: &P2PCapabilities::new(),
        presence: &presence,
        state: &state,
    };
    presence_heartbeat_pass(holdings, &mut failing).await;

    assert!(failing, "the failed heartbeat is reported");
    assert_eq!(
        inner.find_pod(&victim).await.unwrap(),
        None,
        "a closed session must not be left registered to this pod for a full TTL"
    );
}
