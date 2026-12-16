//! BUNDLE message handler -- atomic multi-message operations.
//!
//! Validates all inner SET/PUBLISH messages before applying any (two-phase
//! commit), with the checks each would pass on its own (scope, federation
//! namespace, write rules). If any fails, the entire bundle is rejected.

use clasp_core::{AckMessage, Message, SetMessage, SignalType};
use tracing::debug;

use super::write_check::{check, Kind};
use super::{HandlerContext, MessageResult};

pub(crate) async fn handle(
    bundle: &clasp_core::BundleMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    // PHASE 1: Validate ALL messages first (atomic validation)
    let mut validated_sets: Vec<&SetMessage> = Vec::new();
    let mut validated_pubs: Vec<&clasp_core::PublishMessage> = Vec::new();

    for inner_msg in &bundle.messages {
        match inner_msg {
            Message::Set(set) => {
                if let Err(refusal) =
                    check(ctx, session, &set.address, SignalType::Param, &set.value)
                {
                    let err = refusal.bundle_error(Kind::Set, &set.address, session);
                    return Some(MessageResult::Send(err));
                }
                validated_sets.push(set);
            }
            Message::Publish(pub_msg) => {
                let null = clasp_core::Value::Null;
                let value = pub_msg.value.as_ref().unwrap_or(&null);
                let signal = pub_msg.signal.unwrap_or(SignalType::Event);
                if let Err(refusal) = check(ctx, session, &pub_msg.address, signal, value) {
                    let err = refusal.bundle_error(Kind::Publish, &pub_msg.address, session);
                    return Some(MessageResult::Send(err));
                }
                validated_pubs.push(pub_msg);
            }
            _ => {
                debug!("Ignoring {:?} message type in bundle", inner_msg);
            }
        }
    }

    // PHASE 2: Apply all validated changes atomically
    let mut applied_revisions: Vec<(String, u64)> = Vec::new();

    for set in &validated_sets {
        // Signal transforms, as for a SET on its own.
        let transformed = crate::write_path::transformed(ctx.transforms.as_ref(), set);
        let set: &SetMessage = &transformed;
        match ctx.deliverer.write_param(set, &session.id, None) {
            Ok((revision, frame)) => {
                applied_revisions.push((set.address.clone(), revision));
                // Other pods and rules, as for a SET on its own.
                super::set::applied(set, frame, session, ctx).await;
            }
            Err(e) => {
                // As for a SET on its own: the client hears of it, with or
                // without ACKs.
                debug!("Bundled SET to {} not applied: {}", set.address, e);
                let error = super::set::refused(&set.address, e);
                let _ = ctx.deliverer.reply(session, &error).await;
            }
        }
    }

    for pub_msg in &validated_pubs {
        let inner_msg = Message::Publish((*pub_msg).clone());

        // A P2P signal or announce takes the same route as when it is sent on
        // its own. Fanning a signal out by address would show it to every
        // `/clasp/p2p/signal/**` or `/**` subscriber, on this pod and, through
        // the bus, on every other pod. An error for the signal goes to the
        // sender as it would for a standalone PUBLISH; the bundle is still
        // acknowledged.
        if let Some(result) = super::publish::handle_p2p(pub_msg, &inner_msg, ctx, session).await {
            if let Some(MessageResult::Send(error)) = result {
                let _ = ctx.deliverer.reply(session, &error).await;
            }
            continue;
        }

        // Subscribers, other pods, the journal and rules, as for a PUBLISH
        // on its own.
        super::publish::deliver(pub_msg, &inner_msg, session, ctx).await;
    }

    if !session.wants_acks() {
        return None;
    }
    let ack = Message::Ack(AckMessage {
        address: None,
        revision: applied_revisions.last().map(|(_, r)| *r),
        locked: None,
        holder: None,
        correlation_id: None,
    });
    Some(MessageResult::Send(ack))
}
