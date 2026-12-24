//! A bundle whose timestamp is in the future: checked when it arrives,
//! then held in a task of its own and applied at its time, checked again
//! then. It is dropped if its session ends first (see [`crate::scheduled`]).

use std::sync::Arc;
use std::time::Duration;

use clasp_core::{BundleMessage, ErrorMessage, Message, SecurityMode, TokenValidator};
use dashmap::DashMap;

use super::super::{HandlerContext, MessageResult};
use crate::delivery::Deliverer;
use crate::event_log::EventLog;
use crate::gesture::GestureRegistry;
use crate::p2p::P2PCapabilities;
use crate::scheduled::{MAX_AHEAD, MAX_PENDING, MAX_PENDING_BYTES};
use crate::subscription::SubscriptionManager;
use crate::{RouterConfig, RouterState, Session, SessionId, SignalTransform, WriteValidator};

/// Hold `bundle` until `wait` has passed, then apply it as if it had just
/// arrived. Answers at once only with a refusal.
pub(super) fn schedule(
    bundle: &BundleMessage,
    wait: Duration,
    session: &Arc<Session>,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    if wait > MAX_AHEAD {
        return refuse(
            101,
            format!(
                "A bundle can be scheduled at most {} s ahead",
                MAX_AHEAD.as_secs()
            ),
        );
    }
    // What would be refused at its time is refused now.
    if let Err(refusal) = super::validate(bundle, session, ctx) {
        return Some(MessageResult::Send(*refusal));
    }
    let Some(hold) = session.scheduled.hold(approx_bytes(bundle)) else {
        return refuse(
            429,
            format!(
                "Too many scheduled bundles waiting (at most {MAX_PENDING}, \
                 about {} KiB)",
                MAX_PENDING_BYTES / 1024
            ),
        );
    };

    let owned = Owned::from(ctx);
    let waiting_for = Arc::downgrade(session);
    let mut ended = session.scheduled.ended();
    let bundle = bundle.clone();
    tokio::spawn(async move {
        let _hold = hold;
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            // Never sent on: this resolves when the session is dropped.
            _ = ended.changed() => return,
        }
        let Some(session) = waiting_for.upgrade() else {
            return;
        };
        let session = Some(session);
        let ctx = owned.ctx(&session);
        let Some(session) = session.as_ref() else {
            return;
        };
        if let Some(MessageResult::Send(reply)) = super::apply(&bundle, session, &ctx).await {
            let _ = ctx.deliverer.reply(session, &reply).await;
        }
    });
    None
}

fn refuse(code: u16, message: String) -> Option<MessageResult> {
    Some(MessageResult::Send(Message::Error(ErrorMessage {
        code,
        message,
        address: None,
        correlation_id: None,
    })))
}

/// Roughly the bytes a waiting bundle holds.
fn approx_bytes(bundle: &BundleMessage) -> usize {
    bundle
        .messages
        .iter()
        .map(|message| match message {
            Message::Set(set) => 64 + set.address.len() + set.value.approx_bytes(),
            Message::Publish(publish) => {
                let values = [&publish.value, &publish.payload];
                let held: usize = values
                    .iter()
                    .flat_map(|v| v.iter())
                    .map(|v| v.approx_bytes())
                    .sum();
                let samples = publish.samples.as_ref().map_or(0, |s| s.len() * 8);
                128 + publish.address.len() + held + samples
            }
            _ => 16,
        })
        .sum()
}

/// What a handler context borrows from its connection, owned, so a waiting
/// bundle can be applied after the message that brought it is done. It
/// holds no strong reference to the session.
struct Owned {
    deliverer: Deliverer,
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: Arc<SubscriptionManager>,
    state: Arc<RouterState>,
    config: RouterConfig,
    security_mode: SecurityMode,
    token_validator: Option<Arc<dyn TokenValidator>>,
    p2p_capabilities: Arc<P2PCapabilities>,
    gesture_registry: Option<Arc<GestureRegistry>>,
    write_validator: Option<Arc<dyn WriteValidator>>,
    transforms: Option<Arc<dyn SignalTransform>>,
    bus_interest: Arc<crate::bus_interest::BusInterest>,
    presence: Arc<crate::presence::SessionPresence>,
    event_log: Option<Arc<EventLog>>,
}

impl Owned {
    fn from(ctx: &HandlerContext<'_>) -> Self {
        Self {
            deliverer: ctx.deliverer.clone(),
            sessions: Arc::clone(ctx.sessions),
            subscriptions: Arc::clone(ctx.subscriptions),
            state: Arc::clone(ctx.state),
            config: ctx.config.clone(),
            security_mode: ctx.security_mode,
            token_validator: ctx.token_validator.clone(),
            p2p_capabilities: Arc::clone(ctx.p2p_capabilities),
            gesture_registry: ctx.gesture_registry.clone(),
            write_validator: ctx.write_validator.clone(),
            transforms: ctx.transforms.clone(),
            bus_interest: Arc::clone(ctx.bus_interest),
            presence: Arc::clone(ctx.presence),
            event_log: ctx.event_log.clone(),
        }
    }

    /// A handler context for `session`. Its outbox is the session's own:
    /// replies to a session go through the deliverer in any case.
    fn ctx<'a>(&'a self, session: &'a Option<Arc<Session>>) -> HandlerContext<'a> {
        let outbox = &session
            .as_ref()
            .expect("a scheduled bundle has a session")
            .outbox;
        HandlerContext {
            session,
            outbox,
            deliverer: &self.deliverer,
            sessions: &self.sessions,
            subscriptions: &self.subscriptions,
            state: &self.state,
            config: &self.config,
            security_mode: self.security_mode,
            token_validator: &self.token_validator,
            p2p_capabilities: &self.p2p_capabilities,
            gesture_registry: &self.gesture_registry,
            write_validator: &self.write_validator,
            transforms: &self.transforms,
            bus_interest: &self.bus_interest,
            presence: &self.presence,
            event_log: &self.event_log,
        }
    }
}
