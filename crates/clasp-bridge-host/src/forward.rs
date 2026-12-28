//! The loop that joins a bridge to a router: what the bridge receives from
//! its protocol goes to the router; SETs and events the router delivers
//! under the bridge's namespace go out through the bridge.

use crate::activity::Activity;
use crate::echoes::Echoes;
use crate::error::HostError;
use clasp_bridge::{Bridge, BridgeEvent};
use clasp_client::Clasp;
use clasp_core::{Message, ParamValue, SetMessage, SignalType, SnapshotMessage, Value};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// How [`forward_with`] reports and when it gives up.
#[derive(Clone, Default)]
pub struct Forwarding {
    /// Counted into as messages move.
    pub activity: Arc<Activity>,
    /// End with [`HostError::Router`] when the client has been disconnected
    /// this long, so a host can connect a new one. `None` waits for the
    /// client's own reconnects.
    pub give_up_after: Option<Duration>,
}

/// Run `bridge` against `client` until `shutdown` completes or the bridge
/// ends by itself, which is not an error here.
pub async fn forward(
    bridge: Box<dyn Bridge>,
    client: &Clasp,
    shutdown: impl Future<Output = ()>,
) -> Result<(), HostError> {
    match forward_with(bridge, client, shutdown, Forwarding::default()).await {
        Err(HostError::Ended) => Ok(()),
        other => other,
    }
}

/// Run `bridge` against `client` until `shutdown` completes, which is
/// `Ok`, or something ends it: the bridge stopping by itself
/// ([`HostError::Ended`]), the router lost past `give_up_after`, or the
/// bridge failing to start. The bridge is stopped before this returns.
pub async fn forward_with(
    mut bridge: Box<dyn Bridge>,
    client: &Clasp,
    shutdown: impl Future<Output = ()>,
    how: Forwarding,
) -> Result<(), HostError> {
    tokio::pin!(shutdown);
    let started = tokio::select! {
        started = bridge.start() => Some(started),
        _ = &mut shutdown => None,
    };
    let mut events = match started {
        Some(started) => started.map_err(|e| HostError::Start(e.to_string()))?,
        // Stopped while starting: stop whatever part of it started.
        None => {
            let _ = bridge.stop().await;
            return Ok(());
        }
    };
    let ran = run(&*bridge, &mut events, client, shutdown.as_mut(), &how).await;
    how.activity.forwarding(false);
    let stopped = bridge.stop().await;
    match (ran, stopped) {
        (Err(e), _) => Err(e),
        (Ok(()), Err(e)) => Err(HostError::Stop(e.to_string())),
        (Ok(()), Ok(())) => Ok(()),
    }
}

async fn run(
    bridge: &dyn Bridge,
    events: &mut mpsc::Receiver<BridgeEvent>,
    client: &Clasp,
    mut shutdown: impl Future<Output = ()> + Unpin,
    how: &Forwarding,
) -> Result<(), HostError> {
    let activity = &how.activity;
    let namespace = bridge.namespace().trim_end_matches('/').to_string();
    let pattern = format!("{}/**", namespace);

    let echoes = Arc::new(Echoes::default());
    let (to_bridge, mut from_router) = mpsc::channel::<Outgoing>(1024);
    let overflow = Arc::new(Overflow::default());
    let callback = |held: bool| queue(&echoes, &to_bridge, &overflow, activity, held);
    let subscribed = if bridge.sends_held_values() {
        client.subscribe(&pattern, callback(false)).await
    } else {
        client
            .subscribe_changes(&pattern, callback(false), callback(true))
            .await
    };
    subscribed.map_err(|e| HostError::Router(format!("subscribing to {pattern}: {e}")))?;
    drop(to_bridge);
    info!("Forwarding {} between the bridge and the router", pattern);
    activity.forwarding(true);

    // A bridge with no output (OSC or Art-Net without an output address)
    // fails every send, and a router write fails each time while the client
    // is away: say each once, then count.
    let mut output_warned = false;
    let mut router_warned = false;
    let mut lost_since: Option<Instant> = None;
    let mut check = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(BridgeEvent::ToClasp(message)) => {
                    let count = messages_in(&message);
                    match to_router(client, *message, &echoes).await {
                        Ok(()) => activity.forwarded(count),
                        Err(e) => {
                            let text = e.to_string();
                            if router_warned {
                                debug!("router: {}", text);
                            } else {
                                warn!("router: {} (further router errors are logged at debug)", text);
                                router_warned = true;
                            }
                            activity.router_error(text);
                        }
                    }
                }
                Some(BridgeEvent::Connected) => {
                    info!("bridge connected");
                    activity.link_up();
                }
                Some(BridgeEvent::Disconnected { reason }) => {
                    warn!("bridge disconnected: {}", reason.clone().unwrap_or_default());
                    activity.link_down(reason);
                }
                Some(BridgeEvent::Error(e)) => {
                    warn!("bridge: {}", e);
                    activity.error(e);
                }
                None => {
                    warn!("bridge stopped");
                    return Err(HostError::Ended);
                }
            },
            Some(out) = from_router.recv() => {
                let sent = bridge.send(out.into_message()).await;
                deliver(sent, activity, &mut output_warned);
            }
            // What waited past a full queue, once the queue is through.
            _ = overflow.ready.notified(), if from_router.is_empty() => {
                for out in overflow.take() {
                    let sent = bridge.send(out.into_message()).await;
                    deliver(sent, activity, &mut output_warned);
                }
            }
            _ = check.tick(), if how.give_up_after.is_some() => {
                if client.is_connected() {
                    lost_since = None;
                } else {
                    let since = *lost_since.get_or_insert_with(Instant::now);
                    if how.give_up_after.is_some_and(|limit| since.elapsed() >= limit) {
                        return Err(HostError::Router("lost the connection".into()));
                    }
                }
            }
            _ = &mut shutdown => return Ok(()),
        }
    }
}

fn deliver(sent: clasp_bridge::Result<()>, activity: &Activity, warned: &mut bool) {
    match sent {
        Ok(()) => activity.delivered(),
        Err(e) => {
            if *warned {
                debug!("bridge output: {}", e);
            } else {
                warn!(
                    "bridge output: {} (further output errors are logged at debug)",
                    e
                );
                *warned = true;
            }
            activity.output_error(e.to_string());
        }
    }
}

/// What the router delivered while the queue to the bridge was full: the
/// newest value of each address, in the order the addresses came. A
/// slider dragged past a slow device ends at its last value, never one
/// before it, and the router never shows a value the device was not
/// sent. Once anything waits here, everything after it does too, so no
/// value overtakes a newer one.
#[derive(Default)]
struct Overflow {
    waiting: parking_lot::Mutex<(
        std::collections::VecDeque<String>,
        std::collections::HashMap<String, Outgoing>,
    )>,
    ready: tokio::sync::Notify,
}

impl Overflow {
    /// Keep `out`; true when it took the place of an older value.
    fn keep(&self, out: Outgoing) -> bool {
        let mut waiting = self.waiting.lock();
        let (order, by_address) = &mut *waiting;
        if !by_address.contains_key(&out.address) {
            order.push_back(out.address.clone());
        }
        let replaced = by_address.insert(out.address.clone(), out).is_some();
        drop(waiting);
        self.ready.notify_one();
        replaced
    }

    fn is_empty(&self) -> bool {
        self.waiting.lock().0.is_empty()
    }

    fn take(&self) -> Vec<Outgoing> {
        let mut waiting = self.waiting.lock();
        let (order, by_address) = &mut *waiting;
        order
            .drain(..)
            .filter_map(|address| by_address.remove(&address))
            .collect()
    }
}

/// A value the router delivered, on its way out through the bridge.
struct Outgoing {
    address: String,
    value: Value,
    /// The router already held it (a snapshot), for a bridge that keeps
    /// those apart.
    held: bool,
}

impl Outgoing {
    fn into_message(self) -> Message {
        if self.held {
            // The subscription callback does not carry the revision.
            return Message::Snapshot(SnapshotMessage {
                params: vec![ParamValue {
                    address: self.address,
                    value: self.value,
                    revision: 0,
                    writer: None,
                    timestamp: None,
                }],
                correlation_id: None,
            });
        }
        Message::Set(SetMessage {
            address: self.address,
            value: self.value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }
}

/// A subscription callback that queues what the router delivers for the
/// bridge, leaving out the bridge's own values coming back. A held value
/// is never one coming back, and does not use up the bridge's record of
/// what it sent: the snapshot that answers the SUBSCRIBE can arrive after
/// the bridge's first values went out, holding the same ones, and the
/// SETs coming back after it would pass as writes by someone else (a
/// gateway restarted would write the router's values to its device).
fn queue(
    echoes: &Arc<Echoes>,
    to_bridge: &mpsc::Sender<Outgoing>,
    overflow: &Arc<Overflow>,
    activity: &Arc<Activity>,
    held: bool,
) -> impl Fn(Value, &str) + Send + Sync + 'static {
    let echoes = Arc::clone(echoes);
    let to_bridge = to_bridge.clone();
    let overflow = Arc::clone(overflow);
    let activity = Arc::clone(activity);
    move |value, address| {
        if !held && echoes.is_echo(address, &value) {
            return;
        }
        let out = Outgoing {
            address: address.to_string(),
            value,
            held,
        };
        if !overflow.is_empty() {
            if overflow.keep(out) {
                activity.dropped();
            }
            return;
        }
        match to_bridge.try_send(out) {
            Ok(()) => {}
            // The newest value of each address waits; one it replaces is
            // counted as dropped.
            Err(mpsc::error::TrySendError::Full(out)) => {
                debug!("bridge output queue full; {} waits", address);
                if overflow.keep(out) {
                    activity.dropped();
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }
}

/// How many messages `message` carries: a bundle counts each.
fn messages_in(message: &Message) -> u64 {
    match message {
        Message::Bundle(bundle) => bundle.messages.len() as u64,
        _ => 1,
    }
}

/// Send what a bridge received to the router.
async fn to_router(client: &Clasp, message: Message, echoes: &Echoes) -> clasp_client::Result<()> {
    match message {
        Message::Set(set) => {
            echoes.sent(&set.address, &set.value);
            client.set(&set.address, set.value).await?;
        }
        Message::Publish(publish) => {
            let value = publish.value.or(publish.payload).unwrap_or(Value::Null);
            // The router does not deliver a PUBLISH to its sender, so there
            // is no echo to expect.
            match publish.signal {
                Some(SignalType::Stream) => client.stream(&publish.address, value).await?,
                _ => client.emit(&publish.address, value).await?,
            }
        }
        // Sent whole, so it stays atomic and keeps its time (an OSC timetag).
        Message::Bundle(bundle) => {
            for message in &bundle.messages {
                if let Message::Set(set) = message {
                    echoes.sent(&set.address, &set.value);
                }
            }
            match bundle.timestamp {
                Some(time) => client.bundle_at(bundle.messages, time).await?,
                None => client.bundle(bundle.messages).await?,
            }
        }
        // What the bridge offers, so the router can answer QUERY with it.
        Message::Announce(announce) => {
            client
                .announce(&announce.namespace, announce.signals, announce.meta)
                .await?
        }
        other => debug!("not forwarded: {:?}", other),
    }
    Ok(())
}

#[cfg(test)]
#[path = "forward_tests.rs"]
mod tests;
