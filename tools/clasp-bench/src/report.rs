//! The JSON result of a run.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::run::{Ctx, Role};
use crate::sampler::RelayMemory;
use crate::scenario::{Kind, Scenario, Signal};
use crate::stats::{ClientUsage, Connects, Sequence, Summary};

#[derive(Debug, Serialize)]
pub struct Report {
    pub scenario: Scenario,
    pub started_unix: u64,
    pub elapsed_secs: f64,
    pub connects: Connects,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traffic: Option<Traffic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storm: Option<Storm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejoin: Option<Rejoin>,
    pub client: ClientUsage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<RelayMemory>,
}

#[derive(Debug, Serialize)]
pub struct Traffic {
    pub publishers: u64,
    pub reading_subscribers: u64,
    pub slow_subscribers: u64,
    /// Messages sent in the measured window.
    pub sent: u64,
    /// Deliveries those should make to reading subscribers.
    pub expected: u64,
    pub delivered: u64,
    pub delivery_ratio: f64,
    pub sent_per_sec: f64,
    pub delivered_per_sec: f64,
    pub latency_us: Summary,
    /// With several routers: deliveries whose publisher was on another
    /// router than the receiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cross_router_latency_us: Option<Summary>,
    pub send_lag_us: Summary,
    /// Missing sequence numbers between deliveries: coalesced updates for
    /// params, lost messages for events.
    pub gaps: u64,
    /// Arrived after a later one from the same publisher.
    pub reordered: u64,
    /// Arrived again: the same sequence number twice in a row.
    pub repeated: u64,
    /// Of `repeated`: from a publisher on another router.
    pub repeated_cross_router: u64,
    /// Of `repeated`: the longest since the message was sent.
    pub repeat_age_max_us: u64,
    /// Values an earlier run left in the router's state, received when
    /// subscribing; not in the other counts.
    pub from_earlier_runs: u64,
    /// Connections the router closed during the run: publishers, and
    /// subscribers that were reading. A slow subscriber the router drops
    /// does not notice, as it never reads.
    pub dropped_publishers: u64,
    pub dropped_subscribers: u64,
}

#[derive(Debug, Serialize)]
pub struct Idle {
    pub open: u64,
    pub alive_at_end: u64,
    pub ping_rtt_us: Summary,
}

#[derive(Debug, Serialize)]
pub struct Storm {
    pub reconnected: u64,
    /// Failed attempts that were retried.
    pub retries: u64,
    pub failures: BTreeMap<String, u64>,
    pub reconnect_us: Summary,
    pub all_back_secs: f64,
}

/// With `rejoin`: connections the router closed, and how they got back.
#[derive(Debug, Serialize)]
pub struct Rejoin {
    /// Connections the router closed at least once.
    pub dropped_connections: u64,
    pub drops: u64,
    pub rejoins: u64,
    /// Dropped connections that were not back in when the run closed.
    pub not_back: u64,
    /// From the drop to getting back in.
    pub rejoin_us: Summary,
    /// Open connections per router when the run closed.
    pub open_at_end: Vec<i64>,
}

pub struct Inputs<'a> {
    pub scenario: Scenario,
    pub started_unix: u64,
    pub elapsed_secs: f64,
    pub ctx: &'a Ctx,
    pub roles: &'a [Role],
    pub results: &'a [crate::run::TaskResult],
    pub connect_failures: BTreeMap<String, u64>,
    pub storm: Option<(u64, BTreeMap<String, u64>, f64)>,
    pub relay: Option<RelayMemory>,
}

/// Deliveries the sent messages should make to reading subscribers that
/// got in, a connection's own messages excepted.
fn expected(s: &Scenario, roles: &[Role], results: &[crate::run::TaskResult]) -> u64 {
    let reading = |i: usize| roles[i].is_reading_subscriber() && results[i].connected;
    match s.kind {
        Kind::Fanout => {
            let sent: u64 = results.iter().map(|r| r.sent).sum();
            sent * (0..roles.len()).filter(|&i| reading(i)).count() as u64
        }
        Kind::Fanin => {
            let sent: u64 = results.iter().map(|r| r.sent).sum();
            if reading(0) {
                sent
            } else {
                0
            }
        }
        Kind::Rooms => {
            let mut rooms: BTreeMap<usize, (u64, u64, u64)> = BTreeMap::new();
            for (i, result) in results.iter().enumerate().take(roles.len()) {
                let room = i / s.room_size.max(1);
                let entry = rooms.entry(room).or_default();
                if reading(i) {
                    entry.0 += 1;
                    // Sent by a reader, heard by the other readers.
                    entry.1 += result.sent;
                } else {
                    entry.2 += result.sent;
                }
            }
            rooms
                .values()
                .map(|&(readers, by_readers, by_others)| {
                    by_readers * readers.saturating_sub(1) + by_others * readers
                })
                .sum()
        }
        Kind::Idle | Kind::ReconnectStorm => 0,
    }
}

/// The scenario as the report records it: a token is replaced, so result
/// files can be shared and committed.
pub fn redacted(mut scenario: Scenario) -> Scenario {
    if scenario.token.is_some() {
        scenario.token = Some("(redacted)".into());
    }
    scenario
}

pub fn build(inputs: Inputs<'_>) -> Report {
    let Inputs {
        scenario,
        started_unix,
        elapsed_secs,
        ctx,
        roles,
        results,
        connect_failures,
        storm,
        relay,
    } = inputs;
    let connects = Connects::new(&ctx.connect_latency.merged(), connect_failures);
    let latency = ctx.latency.merged();
    let open = results.iter().filter(|r| r.connected).count() as u64;
    let mut traffic = None;
    let mut idle = None;
    let mut storm_report = None;
    match scenario.kind {
        Kind::Idle => {
            idle = Some(Idle {
                open,
                alive_at_end: results.iter().filter(|r| r.alive).count() as u64,
                ping_rtt_us: Summary::of(&latency),
            });
        }
        Kind::ReconnectStorm => {
            let (reconnected, failures, all_back_secs) = storm.unwrap_or_default();
            storm_report = Some(Storm {
                reconnected,
                retries: results.iter().map(|r| r.retries).sum(),
                failures,
                reconnect_us: Summary::of(&latency),
                all_back_secs,
            });
        }
        Kind::Fanout | Kind::Fanin | Kind::Rooms => {
            let mut seq = Sequence::default();
            for r in results {
                seq.add(&r.seq);
            }
            let sent: u64 = results.iter().map(|r| r.sent).sum();
            let expected = expected(&scenario, roles, results);
            let secs = scenario.duration_secs.max(f64::EPSILON);
            let count = |f: &dyn Fn(&Role) -> bool| roles.iter().filter(|r| f(r)).count() as u64;
            let dropped = |f: &dyn Fn(&Role) -> bool| {
                roles
                    .iter()
                    .zip(results)
                    .filter(|(role, r)| f(role) && r.dropped)
                    .count() as u64
            };
            traffic = Some(Traffic {
                publishers: count(&|r| matches!(r, Role::Publisher { .. })),
                reading_subscribers: count(&|r| r.is_reading_subscriber()),
                slow_subscribers: count(&|r| matches!(r, Role::Subscriber { slow: true, .. })),
                sent,
                expected,
                delivered: seq.delivered,
                delivery_ratio: if expected > 0 {
                    seq.delivered as f64 / expected as f64
                } else {
                    0.0
                },
                sent_per_sec: sent as f64 / secs,
                delivered_per_sec: seq.delivered as f64 / secs,
                latency_us: Summary::of(&latency),
                cross_router_latency_us: (ctx.routers() > 1)
                    .then(|| Summary::of(&ctx.cross_latency.merged())),
                send_lag_us: Summary::of(&ctx.send_lag.merged()),
                gaps: seq.gaps,
                reordered: seq.reordered,
                repeated: seq.repeated,
                repeated_cross_router: seq.repeated_cross,
                repeat_age_max_us: seq.repeat_age_max_us,
                from_earlier_runs: seq.from_earlier_runs,
                dropped_publishers: dropped(&|r| matches!(r, Role::Publisher { .. })),
                dropped_subscribers: dropped(&|r| matches!(r, Role::Subscriber { .. })),
            });
        }
    }
    let rejoin = scenario.rejoin.then(|| Rejoin {
        dropped_connections: results.iter().filter(|r| r.drops > 0).count() as u64,
        drops: results.iter().map(|r| r.drops).sum(),
        rejoins: results.iter().map(|r| r.rejoins).sum(),
        not_back: results
            .iter()
            .filter(|r| r.drops > 0 && !r.in_at_end)
            .count() as u64,
        rejoin_us: Summary::of(&ctx.rejoin_latency.merged()),
        open_at_end: ctx.live.open_now(),
    });
    Report {
        scenario: redacted(scenario),
        started_unix,
        elapsed_secs,
        connects,
        traffic,
        idle,
        storm: storm_report,
        rejoin,
        client: ClientUsage::now(elapsed_secs),
        relay,
    }
}

/// One line per run, for the terminal.
pub fn headline(r: &Report) -> String {
    let mut line = format!(
        "{}: {} of {} connected (connect p99 {} us)",
        r.scenario.name, r.connects.ok, r.connects.attempted, r.connects.latency_us.p99
    );
    if let Some(t) = &r.traffic {
        let what = match r.scenario.signal {
            Signal::Param => "coalesced",
            Signal::Event => "lost",
        };
        line += &format!(
            "; sent {:.0}/s, delivered {:.0}/s ({:.2}%), latency p50 {} p99 {} max {} us, {} {}, {} publishers and {} subscribers dropped",
            t.sent_per_sec,
            t.delivered_per_sec,
            100.0 * t.delivery_ratio,
            t.latency_us.p50,
            t.latency_us.p99,
            t.latency_us.max,
            t.gaps,
            what,
            t.dropped_publishers,
            t.dropped_subscribers
        );
    }
    if let Some(c) = r
        .traffic
        .as_ref()
        .and_then(|t| t.cross_router_latency_us.as_ref())
    {
        line += &format!("; across routers p99 {} us", c.p99);
    }
    if let Some(j) = &r.rejoin {
        line += &format!(
            "; {} dropped, {} not back, rejoin p99 {} us",
            j.dropped_connections, j.not_back, j.rejoin_us.p99
        );
    }
    if let Some(i) = &r.idle {
        line += &format!("; {} of {} alive at the end", i.alive_at_end, i.open);
    }
    if let Some(s) = &r.storm {
        line += &format!(
            "; {} back in {:.2} s after {} retries (p99 {} us)",
            s.reconnected, s.all_back_secs, s.retries, s.reconnect_us.p99
        );
    }
    if let Some(m) = &r.relay {
        line += &format!("; relay {:.1} KB per connection", m.per_connection_kb);
    }
    line += &format!("; client CPU {:.2}/s", r.client.cpu_per_sec);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_not_written_to_the_report() {
        let mut s = Scenario::example(Kind::Idle);
        s.token = Some("cpsk_secret".into());
        let json = serde_json::to_string(&redacted(s)).unwrap();
        assert!(!json.contains("cpsk_secret"), "{json}");
        assert!(json.contains("(redacted)"));
        let none = redacted(Scenario::example(Kind::Idle));
        assert!(none.token.is_none());
    }
}
