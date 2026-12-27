//! Subscribing: plain, resumable, and with limits on what is sent.

use clasp_core::{Message, SubscribeMessage, SubscribeOptions, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::debug;

use super::{Clasp, ClientSubscription, SubscriptionCallback, CURSOR_UNKNOWN};
use crate::error::Result;

/// Limits on what the router sends a subscription, for params and streams
/// (events, gestures and timelines are always sent). Routers before 5.0
/// ignore them.
///
/// The router applies them per connection: when several of the client's
/// subscriptions match an address, it uses the least restrictive (one
/// without limits means every update is sent), and every matching callback
/// gets the same updates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SubscribeLimits {
    /// At most this many updates per second for each address. An update
    /// that comes too soon is held, a newer one replaces it, and the held one
    /// is sent when the interval ends, so the last value always arrives.
    pub max_rate: Option<u32>,
    /// Skip a numeric value (a param's, or a stream sample's) closer than
    /// this to the last one sent for its address. After a value that is not
    /// a number, the next one is sent.
    pub epsilon: Option<f64>,
}

impl SubscribeLimits {
    /// No limits: every update is sent.
    pub const NONE: Self = Self {
        max_rate: None,
        epsilon: None,
    };

    /// At most `per_second` updates a second for each address.
    pub fn max_rate(per_second: u32) -> Self {
        Self {
            max_rate: Some(per_second),
            ..Self::NONE
        }
    }

    /// Skip numeric changes smaller than `epsilon`.
    pub fn epsilon(epsilon: f64) -> Self {
        Self {
            epsilon: Some(epsilon),
            ..Self::NONE
        }
    }

    /// These limits and `epsilon` too.
    pub fn with_epsilon(self, epsilon: f64) -> Self {
        Self {
            epsilon: Some(epsilon),
            ..self
        }
    }

    pub(super) fn options(self, resume: Option<u64>) -> SubscribeOptions {
        SubscribeOptions {
            max_rate: self.max_rate,
            epsilon: self.epsilon,
            resume,
            ..Default::default()
        }
    }
}

impl Clasp {
    /// Subscribe to an address pattern
    pub async fn subscribe<F>(&self, pattern: &str, callback: F) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.add_subscription(
            pattern,
            None,
            SubscribeLimits::NONE,
            Box::new(callback),
            None,
        )
        .await
    }

    /// Subscribe, with the values the router already holds kept apart from
    /// changes.
    ///
    /// `on_change` gets what is sent after the subscription is made: each
    /// SET and PUBLISH that matches. `on_held` gets the values the router
    /// already held: the snapshot that answers the SUBSCRIBE, and the one
    /// after each reconnect. Use it where a value that was already there
    /// must not be acted on as if just sent, such as a bridge to equipment
    /// that keeps its own state: a setpoint the router held from before a
    /// restart is not a new request to write it.
    pub async fn subscribe_changes<F, H>(
        &self,
        pattern: &str,
        on_change: F,
        on_held: H,
    ) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
        H: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.add_subscription(
            pattern,
            None,
            SubscribeLimits::NONE,
            Box::new(on_change),
            Some(Box::new(on_held)),
        )
        .await
    }

    /// Subscribe with a replay cursor, for at-least-once delivery of the
    /// events the router logs.
    ///
    /// On a router that advertises the `resume` feature, events on logged
    /// addresses come with a log sequence. The client keeps the highest one
    /// as this subscription's cursor, sends it when it resubscribes after a
    /// reconnect, and drops any event at or below it, so the callback sees
    /// each logged event once even across disconnects.
    ///
    /// `after` is where to start: `None` starts from the present, `Some(0)`
    /// replays everything the router still holds, and `Some(n)` replays the
    /// events after `n` (a cursor saved from [`cursor`](Self::cursor) by an
    /// earlier run). If the router no longer holds events that old, it sends
    /// ERROR 410 (see [`last_error`](Self::last_error)) and replays what it
    /// has. Events on addresses that are not logged, and every event on a
    /// router without an event log, are delivered as with
    /// [`subscribe`](Self::subscribe).
    pub async fn subscribe_resumable<F>(
        &self,
        pattern: &str,
        after: Option<u64>,
        callback: F,
    ) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        let cursor = AtomicU64::new(after.unwrap_or(CURSOR_UNKNOWN));
        self.add_subscription(
            pattern,
            Some(cursor),
            SubscribeLimits::NONE,
            Box::new(callback),
            None,
        )
        .await
    }

    /// The cursor of a resumable subscription: the log sequence of the last
    /// event it was given, or the position the router reported when the
    /// subscription caught up. `None` for a plain subscription, an unknown
    /// id, or before the router has reported a position.
    pub fn cursor(&self, id: u32) -> Option<u64> {
        self.subscriptions
            .map
            .get(&id)?
            .resume_option()
            .filter(|c| *c != CURSOR_UNKNOWN)
    }

    /// Shorthand for subscribe
    pub async fn on<F>(&self, pattern: &str, callback: F) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.subscribe(pattern, callback).await
    }

    /// Subscribe with limits on how often, and for how small a change, the
    /// router sends updates. See [`SubscribeLimits`].
    ///
    /// ```no_run
    /// # async fn run(client: clasp_client::Clasp) -> clasp_client::Result<()> {
    /// use clasp_client::SubscribeLimits;
    /// // A meter redrawn at 30 frames a second needs no more.
    /// client
    ///     .subscribe_with("/mixer/*/level", SubscribeLimits::max_rate(30), |value, address| {
    ///         println!("{address} = {value:?}");
    ///     })
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn subscribe_with<F>(
        &self,
        pattern: &str,
        limits: SubscribeLimits,
        callback: F,
    ) -> Result<u32>
    where
        F: Fn(Value, &str) + Send + Sync + 'static,
    {
        self.add_subscription(pattern, None, limits, Box::new(callback), None)
            .await
    }

    async fn add_subscription(
        &self,
        pattern: &str,
        cursor: Option<AtomicU64>,
        limits: SubscribeLimits,
        callback: SubscriptionCallback,
        held: Option<SubscriptionCallback>,
    ) -> Result<u32> {
        let id = self.next_request_id();
        let resume = cursor.as_ref().map(|c| c.load(Ordering::SeqCst));
        self.subscriptions.insert(
            id,
            ClientSubscription {
                pattern: pattern.to_string(),
                callback,
                held,
                cursor,
                since: AtomicU64::new(u64::MAX),
                limits,
            },
        );

        let msg = Message::Subscribe(SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: Some(limits.options(resume)),
        });

        self.send_message(&msg).await?;

        debug!("Subscribed to {} (id: {})", pattern, id);
        Ok(id)
    }
}
