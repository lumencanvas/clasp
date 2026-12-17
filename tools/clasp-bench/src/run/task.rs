//! One connection's life: connect, subscribe, then its part of the
//! scenario until the run closes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use clasp_core::{Message, SubscribeMessage};
use tokio::sync::mpsc;

use super::reconnect;
use super::roles::Role;
use super::{Ctx, Phase};
use crate::conn::{self, Ws};
use crate::payload::{self, Stamp};
use crate::stats::Sequence;

/// What a connection reports when it is done.
#[derive(Debug, Default)]
pub struct TaskResult {
    pub connected: bool,
    /// Messages sent in the measured window.
    pub sent: u64,
    pub seq: Sequence,
    /// The router closed the connection before the run did.
    pub dropped: bool,
    /// Idle: answered a PING after the idle period.
    pub alive: bool,
    /// Reconnect storm: got back in.
    pub reconnected: bool,
    /// Reconnect storm and rejoin: failed attempts that were retried.
    pub retries: u64,
    /// Times the router closed this connection.
    pub drops: u64,
    /// Rejoin: times it got back in.
    pub rejoins: u64,
    /// Still in when the run closed.
    pub in_at_end: bool,
}

/// A publisher's place in its schedule, kept across a rejoin so its
/// sequence numbers run on unbroken.
#[derive(Debug, Default)]
struct Schedule {
    seq: u64,
    started: bool,
}

/// Connect and subscribe; the outcome goes to `ready` (a failure kind on
/// error), then the role runs. With `rejoin`, a connection the router
/// closes gets back in and carries on.
pub async fn run(
    ctx: Arc<Ctx>,
    index: usize,
    role: Role,
    ready: mpsc::UnboundedSender<Result<(), String>>,
) -> TaskResult {
    let mut result = TaskResult::default();
    let mut router = index % ctx.routers();
    let mut ws = match open(&ctx, index, router, &role, true).await {
        Ok(ws) => Some(ws),
        Err(e) => {
            let _ = ready.send(Err(conn::failure_kind(&e)));
            return result;
        }
    };
    result.connected = true;
    ctx.live.joined(router, false);
    let _ = ready.send(Ok(()));
    let mut schedule = Schedule::default();
    loop {
        let outcome = match (&role, ws.as_mut()) {
            (_, None) => Ok(()),
            (
                Role::Publisher {
                    id,
                    address,
                    pattern,
                },
                Some(conn),
            ) => {
                let me = Me { index, router };
                let to = Topic {
                    id: *id,
                    address,
                    member: pattern.is_some(),
                };
                publish(&ctx, me, conn, to, &mut schedule, &mut result).await
            }
            (Role::Subscriber { slow: true, .. }, Some(_)) => {
                // Holds the connection without reading.
                ctx.wait_for(Phase::Close).await;
                Ok(())
            }
            (Role::Subscriber { .. }, Some(conn)) => {
                listen(&ctx, Me { index, router }, conn, None, &mut result).await
            }
            (Role::Idle { .. }, Some(_)) => {
                idle(&ctx, index, router, &mut ws, &role, &ready, &mut result).await
            }
        };
        if outcome.is_ok() {
            result.in_at_end = ws.is_some();
            return result;
        }
        result.dropped = true;
        result.drops += 1;
        ctx.live.left(router);
        // Close what is left of it before getting back in.
        drop(ws.take());
        if !ctx.scenario.rejoin || ctx.closing() {
            return result;
        }
        let Some(back) = reconnect::rejoin(&ctx, index, &role, &mut router, &mut result).await
        else {
            return result;
        };
        ctx.live.joined(router, true);
        result.seq.forget();
        ws = Some(back);
    }
}

/// Which connection this is: its index and the router it is on.
#[derive(Clone, Copy)]
struct Me {
    index: usize,
    router: usize,
}

/// What a publisher sends to.
struct Topic<'a> {
    id: u32,
    address: &'a str,
    /// A room member: also hears the others.
    member: bool,
}

/// Connect to `router` and subscribe as `role` asks.
pub(super) async fn open(
    ctx: &Ctx,
    index: usize,
    router: usize,
    role: &Role,
    first: bool,
) -> Result<Ws> {
    let mut ws = ctx.connect(index, router, first).await?;
    let pattern = match role {
        Role::Publisher { pattern, .. } => pattern.clone(),
        Role::Subscriber { pattern, .. } => Some(pattern.clone()),
        Role::Idle { pattern } => pattern.clone(),
    };
    if let Some(pattern) = pattern {
        let subscribe = Message::Subscribe(SubscribeMessage {
            id: 1,
            pattern,
            types: vec![],
            options: None,
        });
        conn::send(&mut ws, &subscribe).await?;
        // The router handles a session's messages in order: the PONG means
        // the subscription is in place.
        round_trip(&mut ws, ctx.connect_timeout()).await?;
    }
    Ok(ws)
}

/// PING and wait for the PONG; the round trip.
async fn round_trip(ws: &mut Ws, timeout: Duration) -> Result<Duration> {
    let start = std::time::Instant::now();
    conn::send(ws, &Message::Ping).await?;
    tokio::time::timeout(timeout, async {
        loop {
            match conn::recv(ws).await? {
                Some(Message::Pong) => return Ok(start.elapsed()),
                Some(other) => {
                    conn::answer(ws, &other).await?;
                }
                None => return Err(anyhow!("closed")),
            }
        }
    })
    .await
    .map_err(|_| anyhow!("no PONG"))?
}

/// Note a delivered message: latency and sequence, if it carries a stamp
/// from another connection. Latency from a publisher on another router is
/// also recorded apart.
fn note(ctx: &Ctx, me: Me, own: Option<u32>, message: &Message, result: &mut TaskResult) {
    let Some(stamp) = payload::stamp_of(message) else {
        return;
    };
    if Some(stamp.publisher) == own {
        return;
    }
    if stamp.run != ctx.run {
        result.seq.from_earlier_runs += 1;
        return;
    }
    let micros = ctx.now_ns().saturating_sub(stamp.sent_ns) / 1000;
    let cross = ctx.routers() > 1 && stamp.router as usize != me.router;
    let counted = ctx.in_window(stamp.sent_ns);
    if counted {
        ctx.latency.record(me.index, micros);
        if cross {
            ctx.cross_latency.record(me.index, micros);
        }
    }
    ctx.live.delivered(me.router, me.index, micros, cross);
    result.seq.note(stamp, counted, cross, micros);
}

/// Read and note deliveries until the run closes.
async fn listen(
    ctx: &Ctx,
    me: Me,
    ws: &mut Ws,
    own: Option<u32>,
    result: &mut TaskResult,
) -> Result<()> {
    let mut phase = ctx.phase.clone();
    loop {
        if *phase.borrow_and_update() == Phase::Close {
            return Ok(());
        }
        tokio::select! {
            message = conn::recv(ws) => {
                let Some(message) = message? else {
                    return Err(anyhow!("closed by the router"));
                };
                if !conn::answer(ws, &message).await? {
                    note(ctx, me, own, &message, result);
                }
            }
            _ = phase.changed() => {}
        }
    }
}

async fn publish(
    ctx: &Ctx,
    me: Me,
    ws: &mut Ws,
    to: Topic<'_>,
    schedule: &mut Schedule,
    result: &mut TaskResult,
) -> Result<()> {
    let (_from_ns, stop_ns) = ctx.wait_for_run().await;
    let s = &ctx.scenario;
    let period_ns = (1e9 / s.rate) as u64;
    let first_ns = if schedule.started {
        // Back after a rejoin: carry on from now, the sequence unbroken.
        ctx.now_ns().saturating_sub(schedule.seq * period_ns)
    } else {
        // Spread the publishers over one period, so they do not all send
        // at the same instant.
        schedule.started = true;
        ctx.now_ns() + period_ns * (to.id as u64 % 1000) / 1000
    };
    let own = to.member.then_some(to.id);
    loop {
        let due_ns = first_ns + schedule.seq * period_ns;
        if due_ns >= stop_ns {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(ctx.instant_at(due_ns)) => {
                let now_ns = ctx.now_ns();
                let stamp = Stamp {
                    publisher: to.id,
                    seq: schedule.seq,
                    sent_ns: now_ns,
                    router: me.router as u32,
                    run: ctx.run,
                };
                let message = payload::message(s.signal, to.address, stamp, s.payload_bytes);
                conn::send(ws, &message).await?;
                ctx.live.sent();
                if ctx.in_window(now_ns) {
                    result.sent += 1;
                    ctx.send_lag.record(me.index, now_ns.saturating_sub(due_ns) / 1000);
                }
                schedule.seq += 1;
            }
            message = conn::recv(ws) => {
                let Some(message) = message? else {
                    return Err(anyhow!("closed by the router"));
                };
                if !conn::answer(ws, &message).await? && to.member {
                    note(ctx, me, own, &message, result);
                }
            }
        }
    }
    // Keep reading (ACKs, and the room's messages still in flight).
    listen(ctx, me, ws, own, result).await
}

/// Idle: answer PINGs; at the check, PING the router once; in a storm,
/// drop the connection and get back in. `ws` is `None` if the storm
/// reconnect failed.
async fn idle(
    ctx: &Ctx,
    index: usize,
    router: usize,
    ws: &mut Option<Ws>,
    role: &Role,
    ready: &mpsc::UnboundedSender<Result<(), String>>,
    result: &mut TaskResult,
) -> Result<()> {
    let mut phase = ctx.phase.clone();
    loop {
        let Some(conn) = ws.as_mut() else {
            return Ok(());
        };
        let now = *phase.borrow_and_update();
        match now {
            Phase::Check => {
                match round_trip(conn, Duration::from_secs(5)).await {
                    Ok(rtt) => {
                        result.alive = true;
                        ctx.latency.record(index, rtt.as_micros() as u64);
                        let _ = ready.send(Ok(()));
                    }
                    Err(_) => {
                        result.alive = false;
                        let _ = ready.send(Err("no_pong".to_string()));
                    }
                }
                ctx.wait_for(Phase::Close).await;
                return Ok(());
            }
            Phase::Storm => {
                *ws = None;
                match reconnect::after_storm(ctx, index, router, role, result).await {
                    Ok(mut back) => {
                        let _ = ready.send(Ok(()));
                        // Stay in until the run closes.
                        let outcome =
                            listen(ctx, Me { index, router }, &mut back, None, result).await;
                        *ws = Some(back);
                        return outcome;
                    }
                    Err(e) => {
                        let _ = ready.send(Err(conn::failure_kind(&e)));
                        return Ok(());
                    }
                }
            }
            Phase::Close => return Ok(()),
            _ => {}
        }
        tokio::select! {
            message = conn::recv(conn) => {
                let Some(message) = message? else {
                    return Err(anyhow!("closed by the router"));
                };
                conn::answer(conn, &message).await?;
            }
            _ = phase.changed() => {}
        }
    }
}
