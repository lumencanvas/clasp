//! BUNDLE message handler -- atomic multi-message operations.
//!
//! Validates all inner SET/PUBLISH messages before applying any (two-phase
//! commit), with the checks each would pass on its own (scope, federation
//! namespace, write rules). If any fails, the entire bundle is rejected.
//! A bundle with a timestamp in the future waits until then (see
//! `scheduled`).

use clasp_core::{AckMessage, BundleMessage, Message, PublishMessage, SetMessage, SignalType};
use tracing::debug;

use super::write_check::{check, Kind};
use super::{HandlerContext, MessageResult};
use crate::Session;

mod scheduled;

pub(crate) async fn handle(
    bundle: &BundleMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;
    if let Some(wait) = bundle.timestamp.and_then(crate::scheduled::wait_until) {
        return scheduled::schedule(bundle, wait, session, ctx);
    }
    apply(bundle, session, ctx).await
}

/// The SETs and PUBLISHes of a bundle, once each has passed the checks it
/// would pass on its own; or the error that refuses the whole bundle.
type Validated<'b> = (Vec<&'b SetMessage>, Vec<&'b PublishMessage>);

fn validate<'b>(
    bundle: &'b BundleMessage,
    session: &Session,
    ctx: &HandlerContext<'_>,
) -> Result<Validated<'b>, Box<Message>> {
    let mut validated_sets: Vec<&SetMessage> = Vec::new();
    let mut validated_pubs: Vec<&PublishMessage> = Vec::new();

    for inner_msg in &bundle.messages {
        match inner_msg {
            Message::Set(set) => {
                if let Err(refusal) =
                    check(ctx, session, &set.address, SignalType::Param, &set.value)
                {
                    return Err(Box::new(refusal.bundle_error(
                        Kind::Set,
                        &set.address,
                        session,
                    )));
                }
                validated_sets.push(set);
            }
            Message::Publish(pub_msg) => {
                let null = clasp_core::Value::Null;
                let value = pub_msg.value.as_ref().unwrap_or(&null);
                let signal = pub_msg.signal.unwrap_or(SignalType::Event);
                if let Err(refusal) = check(ctx, session, &pub_msg.address, signal, value) {
                    return Err(Box::new(refusal.bundle_error(
                        Kind::Publish,
                        &pub_msg.address,
                        session,
                    )));
                }
                validated_pubs.push(pub_msg);
            }
            _ => {
                debug!("Ignoring {:?} message type in bundle", inner_msg);
            }
        }
    }
    Ok((validated_sets, validated_pubs))
}

/// Validate every entry, then apply them all.
async fn apply(
    bundle: &BundleMessage,
    session: &Session,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let (validated_sets, validated_pubs) = match validate(bundle, session, ctx) {
        Ok(validated) => validated,
        Err(refusal) => return Some(MessageResult::Send(*refusal)),
    };

    // Conditional SETs read the buckets where this pod's copy may be old,
    // all at once and before any SET applies, so the bundle applies without
    // waiting on NATS between its SETs. A transform changes only the value.
    futures::future::join_all(
        validated_sets
            .iter()
            .map(|set| crate::write_path::read_for_condition(set, ctx.state, ctx.bus_interest)),
    )
    .await;

    // Apply all validated changes atomically
    let mut applied_revisions: Vec<(String, u64)> = Vec::new();

    for set in &validated_sets {
        // Signal transforms, as for a SET on its own.
        let transformed = crate::write_path::transformed(ctx.transforms.as_ref(), set);
        let set: &SetMessage = &transformed;
        // A strict SET waits for the buckets; the next SET waits for it, so
        // the bundle's SETs apply in order.
        match super::set::store(set, session, ctx).await {
            Ok((revision, frame)) => {
                applied_revisions.push((set.address.clone(), revision));
                // Other pods and rules, as for a SET on its own.
                super::set::applied(set, frame, session, ctx).await;
            }
            Err(error) => {
                // As for a SET on its own: the client hears of it, with or
                // without ACKs.
                debug!("Bundled SET to {} not applied", set.address);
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
