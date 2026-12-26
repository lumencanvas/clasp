//! Closing every session that holds a token, when the token is revoked, so
//! revoking takes effect now instead of at the next token recheck.

use super::RouterAdmin;

impl RouterAdmin {
    /// Disconnect each session on this pod whose token `holds` picks, with
    /// `reason`. Returns how many were closed. The token is only shown to
    /// `holds`, never returned.
    pub async fn disconnect_holders(&self, holds: impl Fn(&str) -> bool, reason: &str) -> usize {
        let ids: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| s.token.as_deref().is_some_and(&holds))
            .map(|s| s.id.clone())
            .collect();
        let mut closed = 0;
        for id in ids {
            if self.disconnect(&id, reason).await {
                closed += 1;
            }
        }
        closed
    }
}
