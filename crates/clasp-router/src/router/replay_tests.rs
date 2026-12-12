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
    replay(router, token, None).await
}

/// The addresses `peer` is sent for a REPLAY of `/public/*` with `limit`.
async fn replay(router: &Router, token: Option<&str>, limit: Option<u32>) -> Vec<String> {
    let peer = Peer::connect_with_token(router, token.map(str::to_string)).await;

    peer.send(Message::Replay(clasp_core::ReplayMessage {
        pattern: "/public/*".to_string(),
        from: None,
        to: None,
        limit,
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

/// A journal holding more `/public/*` entries than one REPLAY may send.
fn long_journal() -> Arc<LeakyJournal> {
    let count = crate::handlers::control::MAX_REPLAY_ENTRIES as usize + 500;
    let entries = (0..count)
        .map(|i| {
            JournalEntry::from_set(
                format!("/public/{i}"),
                clasp_core::Value::Int(1),
                1,
                "author".to_string(),
                1,
            )
        })
        .collect();
    Arc::new(LeakyJournal(entries))
}

#[tokio::test]
async fn replay_sends_at_most_the_server_maximum() {
    let max = crate::handlers::control::MAX_REPLAY_ENTRIES as usize;
    let router = Router::new(RouterConfig::default()).with_journal(long_journal());
    assert_eq!(replay(&router, None, None).await.len(), max);
    assert_eq!(replay(&router, None, Some(u32::MAX)).await.len(), max);
    assert_eq!(replay(&router, None, Some(3)).await.len(), 3);
}
