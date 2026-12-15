//! One connection's life: connect, subscribe, then its part of the
//! scenario until the run closes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use clasp_core::{Message, SubscribeMessage};
use tokio::sync::mpsc;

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
    /// Reconnect storm: failed attempts before the last one.
    pub retries: u64,
}

/// Connect and subscribe; the outcome goes to `ready` (a failure kind on
/// error), then the role runs.
pub async fn run(
    ctx: Arc<Ctx>,
    index: usize,
    role: Role,
    ready: mpsc::UnboundedSender<Result<(), String>>,
) -> TaskResult {
    let mut result = TaskResult::default();
    let mut ws = match open(&ctx, index, &role, true).await {
        Ok(ws) => ws,
        Err(e) => {
            let _ = ready.send(Err(conn::failure_kind(&e)));
            return result;
        }
    };
    result.connected = true;
    let _ = ready.send(Ok(()));
    let outcome = match &role {
        Role::Publisher {
            id,
            address,
            pattern,
        } => {
            publish(
                &ctx,
                index,
                &mut ws,
                *id,
                address,
                pattern.is_some(),
                &mut result,
            )
            .await
        }
        Role::Subscriber { slow: true, .. } => {
            // Holds the connection without reading.
            ctx.wait_for(Phase::Close).await;
            Ok(())
        }
        Role::Subscriber { .. } => listen(&ctx, index, &mut ws, None, &mut result).await,
        Role::Idle { .. } => idle(&ctx, index, ws, &role, &ready, &mut result).await,
    };
    if outcome.is_err() {
        result.dropped = true;
    }
    result
}

async fn open(ctx: &Ctx, index: usize, role: &Role, first: bool) -> Result<Ws> {
    let mut ws = ctx.connect(index, first).await?;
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
/// from another connection.
fn note(ctx: &Ctx, index: usize, own: Option<u32>, message: &Message, result: &mut TaskResult) {
    let Some(stamp) = payload::stamp_of(message) else {
        return;
    };
    if Some(stamp.publisher) == own {
        return;
    }
    let counted = ctx.in_window(stamp.sent_ns);
    if counted {
        let micros = ctx.now_ns().saturating_sub(stamp.sent_ns) / 1000;
        ctx.latency.record(index, micros);
    }
    result.seq.note(stamp, counted);
}

/// Read and note deliveries until the run closes.
async fn listen(
    ctx: &Ctx,
    index: usize,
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
                    note(ctx, index, own, &message, result);
                }
            }
            _ = phase.changed() => {}
        }
    }
}

async fn publish(
    ctx: &Ctx,
    index: usize,
    ws: &mut Ws,
    id: u32,
    address: &str,
    member: bool,
    result: &mut TaskResult,
) -> Result<()> {
    let (_from_ns, stop_ns) = ctx.wait_for_run().await;
    let s = &ctx.scenario;
    let period_ns = (1e9 / s.rate) as u64;
    // Spread the publishers over one period, so they do not all send at
    // the same instant.
    let offset = period_ns * (id as u64 % 1000) / 1000;
    let first_ns = ctx.now_ns() + offset;
    let mut seq = 0u64;
    let own = member.then_some(id);
    loop {
        let due_ns = first_ns + seq * period_ns;
        if due_ns >= stop_ns {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(ctx.instant_at(due_ns)) => {
                let now_ns = ctx.now_ns();
                let stamp = Stamp { publisher: id, seq, sent_ns: now_ns };
                let message = payload::message(s.signal, address, stamp, s.payload_bytes);
                conn::send(ws, &message).await?;
                if ctx.in_window(now_ns) {
                    result.sent += 1;
                    ctx.send_lag.record(index, now_ns.saturating_sub(due_ns) / 1000);
                }
                seq += 1;
            }
            message = conn::recv(ws) => {
                let Some(message) = message? else {
                    return Err(anyhow!("closed by the router"));
                };
                if !conn::answer(ws, &message).await? && member {
                    note(ctx, index, own, &message, result);
                }
            }
        }
    }
    // Keep reading (ACKs, and the room's messages still in flight).
    listen(ctx, index, ws, own, result).await
}

/// A fraction in [0, 1) for `n`, spread evenly over consecutive `n`.
fn spread(n: f64) -> f64 {
    (n * 0.618_033_988_749_895).fract()
}

/// Reconnect after a storm: wait for this client's turn in the spread
/// window, then try, backing off between failures. The time from the
/// first attempt to getting back in is recorded.
async fn reconnect(ctx: &Ctx, index: usize, role: &Role, result: &mut TaskResult) -> Result<Ws> {
    let s = &ctx.scenario;
    tokio::time::sleep(Duration::from_secs_f64(
        s.storm_spread_secs * spread(index as f64),
    ))
    .await;
    let started = std::time::Instant::now();
    let mut attempt = 0;
    loop {
        match open(ctx, index, role, false).await {
            Ok(ws) => {
                result.reconnected = true;
                ctx.latency
                    .record(index, started.elapsed().as_micros() as u64);
                return Ok(ws);
            }
            Err(e) if attempt >= s.reconnect_retries => return Err(e),
            Err(_) => {
                attempt += 1;
                result.retries += 1;
                let base = 0.1 * 2f64.powi(attempt as i32 - 1);
                let jitter = 0.5 + spread(index as f64 + attempt as f64 * 0.414);
                tokio::time::sleep(Duration::from_secs_f64((base * jitter).min(5.0))).await;
            }
        }
    }
}

async fn idle(
    ctx: &Ctx,
    index: usize,
    mut ws: Ws,
    role: &Role,
    ready: &mpsc::UnboundedSender<Result<(), String>>,
    result: &mut TaskResult,
) -> Result<()> {
    let mut phase = ctx.phase.clone();
    loop {
        let now = *phase.borrow_and_update();
        match now {
            Phase::Check => {
                match round_trip(&mut ws, Duration::from_secs(5)).await {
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
                drop(ws);
                match reconnect(ctx, index, role, result).await {
                    Ok(mut ws) => {
                        let _ = ready.send(Ok(()));
                        // Stay in until the run closes.
                        return listen(ctx, index, &mut ws, None, result).await;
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
            message = conn::recv(&mut ws) => {
                let Some(message) = message? else {
                    return Err(anyhow!("closed by the router"));
                };
                conn::answer(&mut ws, &message).await?;
            }
            _ = phase.changed() => {}
        }
    }
}
