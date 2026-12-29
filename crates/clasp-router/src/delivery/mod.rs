//! Every frame the router sends a client goes through this module.
//!
//! A session's transport is wrapped in an `Outbox` whose write methods
//! are private to this module, so there is no other way to reach a client.
//! On the way out each frame is admitted for its recipient by
//! `policy`: the session's token must hold a read or admin scope for the
//! address, and the application's [`SnapshotFilter`] must leave the value
//! visible (rewriting it where it redacts). That holds for live fan-out
//! of every signal type, LOGGED events and their catch-up, gesture flushes,
//! rule actions, MQTT and OSC writes, values from other pods and their
//! state-sync replies, replies to GET, QUERY and REPLAY, snapshots, MQTT
//! retained values and federation sync.
//!
//! The [`oracle`] checks the same rules on every frame an outbox writes in
//! the router's tests and in builds with the `egress-oracle` feature.

mod fanout;
mod inbound;
mod logged;
pub mod oracle;
mod outbox;
mod policy;
mod raw;
mod reply;
#[cfg(feature = "rules")]
mod rules;
mod settle;
mod slashless;
mod traffic;
mod welcome;
mod write;
pub use welcome::WelcomeSnapshot;

use dashmap::DashMap;
use std::sync::Arc;

use crate::{
    session::{Session, SessionId},
    state::RouterState,
    subscription::SubscriptionManager,
};

pub(crate) use logged::Published;
pub(crate) use outbox::Outbox;
pub use policy::{SnapshotFilter, Visibility};
pub(crate) use raw::{disconnect_lagging, disconnect_to_resume, probe};
pub(crate) use reply::error_now;

/// The router's default per-session subscription limit, for adapters run
/// without a router.
pub(crate) const DEFAULT_MAX_SUBSCRIPTIONS: usize = 1000;

/// Delivers frames to this pod's sessions, each getting what its scopes
/// and the application's visibility policy let it see.
///
/// Cheap to clone. Get one from [`Router::deliverer`](crate::Router::deliverer)
/// once the router is configured.
#[derive(Clone)]
pub struct Deliverer {
    pub(crate) sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    pub(crate) subscriptions: Arc<SubscriptionManager>,
    policy: policy::Policy,
    /// Set on every session attached, so the router and the adapters hold
    /// clients to the same limit.
    rate_limit: crate::RateLimit,
    /// Subscriptions one session may hold (0 = unlimited): the router's
    /// `max_subscriptions_per_session`, for CLASP and MQTT sessions alike.
    max_subscriptions: usize,
    /// The router's rules, run for a write from any protocol.
    #[cfg(feature = "rules")]
    rules: Option<Arc<parking_lot::Mutex<clasp_rules::RulesEngine>>>,
    /// What a new session gets after WELCOME.
    welcome: WelcomeSnapshot,
    /// What clients were told no, router wide (see [`crate::refusals`]).
    refusals: Arc<crate::refusals::Refusals>,
}

impl Deliverer {
    pub(crate) fn new(
        sessions: Arc<DashMap<SessionId, Arc<Session>>>,
        subscriptions: Arc<SubscriptionManager>,
        state: Arc<RouterState>,
        filter: Option<Arc<dyn SnapshotFilter>>,
    ) -> Self {
        Self {
            sessions,
            subscriptions,
            policy: policy::Policy::new(filter, state),
            rate_limit: crate::RateLimit::OFF,
            max_subscriptions: DEFAULT_MAX_SUBSCRIPTIONS,
            #[cfg(feature = "rules")]
            rules: None,
            welcome: WelcomeSnapshot::Full,
            refusals: Default::default(),
        }
    }

    /// Count refusals in `refusals`, the router's, instead of a count of
    /// this deliverer's own.
    pub(crate) fn with_refusals(mut self, refusals: Arc<crate::refusals::Refusals>) -> Self {
        self.refusals = refusals;
        self
    }

    pub(crate) fn refusals(&self) -> &crate::refusals::Refusals {
        &self.refusals
    }

    pub(crate) fn with_rate_limit(mut self, limit: crate::RateLimit) -> Self {
        self.rate_limit = limit;
        self
    }

    pub(crate) fn with_max_subscriptions(mut self, max: usize) -> Self {
        self.max_subscriptions = max;
        self
    }

    /// Subscriptions one session may hold; 0 is unlimited.
    pub(crate) fn max_subscriptions(&self) -> usize {
        self.max_subscriptions
    }

    /// Open a session on a connection's outbox. Only the delivery module
    /// hands out the transport.
    pub(crate) fn session_on(outbox: &Outbox, name: String, features: Vec<String>) -> Session {
        let session = Session::new(outbox.transport(), name, features);
        if let Some(peer) = outbox.peer() {
            session.set_peer(peer);
        }
        session
    }

    /// Take a session the router or an adapter opened into delivery. In
    /// test builds and with the `egress-oracle` feature, every frame it is
    /// sent from now on is checked by the oracle.
    pub(crate) fn attach(&self, session: &Arc<Session>) {
        session.set_rate_limit(self.rate_limit);
        session.outbox.bind(session, &self.policy);
    }

    /// Deliver a SET or PUBLISH to this pod's subscribers, each getting
    /// what its scopes and the visibility policy let it see. A SET must
    /// already be applied to state; nothing is written here. Anything else
    /// is ignored.
    ///
    /// For code outside the router that brings signals in from elsewhere,
    /// such as a federation leaf.
    pub fn deliver(&self, message: &clasp_core::Message) {
        let (address, signal) = match message {
            clasp_core::Message::Set(set) => (&set.address, Some(clasp_core::SignalType::Param)),
            clasp_core::Message::Publish(publish) => (&publish.address, publish.signal),
            _ => return,
        };
        let subscribers = self.subscriptions.find_subscribers(address, signal);
        if subscribers.is_empty() {
            return;
        }
        if let Ok(frame) = clasp_core::codec::encode(message) {
            self.fanout(message, &frame, &subscribers, None);
        }
    }

    /// Execute rule actions on this pod only: SETs are applied to state and
    /// delivered, PUBLISHes delivered, each to the subscribers that may see
    /// it. Nothing is sent to other pods, which suits rules every pod runs
    /// on its own, such as an interval timer. A SET to a strict address is
    /// applied here too, not decided in the param buckets.
    #[cfg(feature = "rules")]
    pub fn execute_rule_actions(&self, actions: Vec<clasp_rules::PendingAction>) {
        let _ = self.apply_rule_actions(actions);
    }
}
#[cfg(test)]
mod logged_tests;
#[cfg(test)]
mod tests;
