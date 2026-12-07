//! REPLAY sends only entries the pattern matches and the session may read,
//! whatever the journal returns.

use super::session_lifecycle_tests::{authenticated_router, eventually, Peer, TOKEN_A};
use super::*;
use clasp_journal::{JournalEntry, ParamSnapshot};

/// A journal that ignores the pattern and returns every entry, as a backend
/// with a matching bug would.
struct LeakyJournal(Vec<JournalEntry>);

#[async_trait::async_trait]
impl Journal for LeakyJournal {
    async fn append(&self, _entry: JournalEntry) -> clasp_journal::Result<u64> {
        Ok(0)
    }
    async fn query(
        &self,
        _pattern: &str,
        _from: Option<u64>,
        _to: Option<u64>,
        _limit: Option<u32>,
        _types: &[SignalType],
    ) -> clasp_journal::Result<Vec<JournalEntry>> {
        Ok(self.0.clone())
    }
    async fn since(
        &self,
        _seq: u64,
        _limit: Option<u32>,
    ) -> clasp_journal::Result<Vec<JournalEntry>> {
        Ok(vec![])
    }
    async fn latest_seq(&self) -> clasp_journal::Result<u64> {
        Ok(0)
    }
    async fn snapshot(&self, _state: &[ParamSnapshot]) -> clasp_journal::Result<u64> {
        Ok(0)
    }
    async fn load_snapshot(&self) -> clasp_journal::Result<Option<Vec<ParamSnapshot>>> {
        Ok(None)
    }
    async fn compact(&self, _before_seq: u64) -> clasp_journal::Result<u64> {
        Ok(0)
    }
    async fn len(&self) -> clasp_journal::Result<usize> {
        Ok(self.0.len())
    }
}

/// Entries a REPLAY of `/public/*` must not send, around the one it must.
fn journal() -> Arc<LeakyJournal> {
    let entries = ["/public/a", "/public/x/secret", "/PUBLIC/secret", "/secret"]
        .into_iter()
        .map(|address| {
            JournalEntry::from_set(
                address.to_string(),
                clasp_core::Value::Int(1),
                1,
                "author".to_string(),
                1,
            )
        })
        .collect();
    Arc::new(LeakyJournal(entries))
}

/// The addresses `peer` is sent for a REPLAY of `/public/*`.
async fn replay_public(router: &Router, token: Option<&str>) -> Vec<String> {
    let peer = Peer::connect_with_token(router, token.map(str::to_string)).await;

    peer.send(Message::Replay(clasp_core::ReplayMessage {
        pattern: "/public/*".to_string(),
        from: None,
        to: None,
        limit: None,
        types: vec![],
    }))
    .await;
    peer.send(Message::Ping).await;
    assert!(eventually(|| peer.sent.lock().iter().any(|m| matches!(m, Message::Pong))).await);

    let replayed: Vec<String> = peer
        .sent
        .lock()
        .iter()
        .filter_map(|m| match m {
            Message::Set(set) => Some(set.address.clone()),
            _ => None,
        })
        .collect();
    replayed
}

#[tokio::test]
async fn replay_sends_only_what_the_pattern_matches() {
    let router = Router::new(RouterConfig::default()).with_journal(journal());
    assert_eq!(replay_public(&router, None).await, ["/public/a"]);
}

#[tokio::test]
async fn replay_sends_only_what_the_pattern_matches_and_the_scope_allows() {
    let router = authenticated_router(&[(TOKEN_A, "read:/public/*", None)]).with_journal(journal());
    assert_eq!(replay_public(&router, Some(TOKEN_A)).await, ["/public/a"]);
}
