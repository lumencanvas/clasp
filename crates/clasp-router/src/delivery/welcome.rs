//! The snapshot a new session is sent after WELCOME.

use super::Deliverer;
use crate::session::Session;

/// What a new session is sent after WELCOME.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WelcomeSnapshot {
    /// Every param the session may read, as before 5.0.
    #[default]
    Full,
    /// An empty SNAPSHOT: the session gets params through its subscriptions
    /// (each SUBSCRIBE is answered with a snapshot of what it matches), and a
    /// GET asks the router. Connecting then costs nothing in proportion to
    /// the state held, which matters when many clients reconnect to a
    /// cluster pod at once; in a cluster each pod's full snapshot also held
    /// only what that pod had seen. A federation peer is still sent the full
    /// snapshot.
    Empty,
}

impl Deliverer {
    pub(crate) fn with_welcome_snapshot(mut self, policy: WelcomeSnapshot) -> Self {
        self.welcome = policy;
        self
    }

    /// Send `session` its snapshot after WELCOME. Sent even when empty, so
    /// the client knows its initial state is complete.
    pub(crate) async fn send_welcome_snapshot(&self, session: &Session) {
        #[cfg(feature = "federation")]
        let full = self.welcome == WelcomeSnapshot::Full || session.is_federation_peer();
        #[cfg(not(feature = "federation"))]
        let full = self.welcome == WelcomeSnapshot::Full;
        let params = if full {
            self.policy.state().full_snapshot().params
        } else {
            Vec::new()
        };
        self.send_snapshot(session, params, true).await;
    }
}
