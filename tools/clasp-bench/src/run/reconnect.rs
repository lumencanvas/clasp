//! Getting back in: every client at once in a reconnect storm, and one
//! client after the router closed its connection (`rejoin`).

use std::time::{Duration, Instant};

use anyhow::Result;

use super::roles::Role;
use super::task::{open, TaskResult};
use super::{Ctx, Phase};
use crate::conn::Ws;

/// A fraction in [0, 1) for `n`, spread evenly over consecutive `n`.
pub fn spread(n: f64) -> f64 {
    (n * 0.618_033_988_749_895).fract()
}

/// The wait before retry `attempt` (from 1): exponential from 100 ms,
/// with jitter, at most 5 s.
fn backoff(index: usize, attempt: u32) -> Duration {
    let base = 0.1 * 2f64.powi(attempt as i32 - 1);
    let jitter = 0.5 + spread(index as f64 + attempt as f64 * 0.414);
    Duration::from_secs_f64((base * jitter).min(5.0))
}

/// After a storm: wait for this client's turn in the spread window, then
/// try, backing off between failures. The time from the first attempt to
/// getting back in is recorded.
pub async fn after_storm(
    ctx: &Ctx,
    index: usize,
    router: usize,
    role: &Role,
    result: &mut TaskResult,
) -> Result<Ws> {
    let s = &ctx.scenario;
    tokio::time::sleep(Duration::from_secs_f64(
        s.storm_spread_secs * spread(index as f64),
    ))
    .await;
    let started = Instant::now();
    let mut attempt = 0;
    loop {
        match open(ctx, index, router, role, false).await {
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
                tokio::time::sleep(backoff(index, attempt)).await;
            }
        }
    }
}

/// After the router closed the connection: wait for this client's turn in
/// the spread window, then try the routers in turn (the next one first,
/// when there are several), backing off between failures, until in or
/// the run closes. The time from the drop to getting back in is recorded.
/// `router` becomes the one it got into; `None` if the run closed first.
pub async fn rejoin(
    ctx: &Ctx,
    index: usize,
    role: &Role,
    router: &mut usize,
    result: &mut TaskResult,
) -> Option<Ws> {
    let dropped = Instant::now();
    let routers = ctx.routers();
    let mut phase = ctx.phase.clone();
    let attempts = async {
        tokio::time::sleep(Duration::from_secs_f64(
            ctx.scenario.storm_spread_secs * spread(index as f64),
        ))
        .await;
        let mut attempt = 0u32;
        loop {
            let next = (*router + 1 + attempt as usize) % routers;
            if let Ok(ws) = open(ctx, index, next, role, false).await {
                *router = next;
                return ws;
            }
            attempt += 1;
            result.retries += 1;
            tokio::time::sleep(backoff(index, attempt.min(16))).await;
        }
    };
    let ws = tokio::select! {
        ws = attempts => ws,
        _ = phase.wait_for(|p| *p == Phase::Close) => return None,
    };
    result.rejoins += 1;
    ctx.rejoin_latency
        .record(index, dropped.elapsed().as_micros() as u64);
    Some(ws)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_stops_at_five_seconds() {
        assert!(backoff(0, 1) < Duration::from_millis(160));
        assert!(backoff(0, 4) > backoff(0, 1));
        assert!(backoff(3, 16) <= Duration::from_secs(5));
    }
}
