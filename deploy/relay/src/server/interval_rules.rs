//! Rules with an interval trigger, run from the engine as it is now: a rule
//! added, changed, turned off or removed while the relay runs (from the
//! console, say) takes effect within a second, with no restart.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clasp_router::{Router, RouterState};

/// When each interval rule is next due.
#[derive(Default)]
struct Schedule {
    due: HashMap<String, (u64, Instant)>,
    warned: HashSet<String>,
}

impl Schedule {
    /// The rules in `current` (id and period in seconds) that are due at
    /// `now`. A rule seen for the first time, or with a new period, is due
    /// at once and then every period, as a timer started at that moment.
    fn take_due(&mut self, current: &[(String, u64)], now: Instant) -> Vec<String> {
        self.due
            .retain(|id, _| current.iter().any(|(c, _)| c == id));
        let mut out = Vec::new();
        for (id, seconds) in current {
            if *seconds == 0 {
                // A zero period would panic a timer, as it did in 4.5.
                if self.warned.insert(id.clone()) {
                    tracing::warn!(
                        "Rule '{id}' has on_interval seconds 0 and never runs: give at least 1"
                    );
                }
                continue;
            }
            let period = Duration::from_secs(*seconds);
            let entry = self.due.entry(id.clone()).or_insert((*seconds, now));
            if entry.0 != *seconds {
                *entry = (*seconds, now);
            }
            if now >= entry.1 {
                // A period too long to add to a clock time never comes round.
                let (Some(next), Some(from_now)) =
                    (entry.1.checked_add(period), now.checked_add(period))
                else {
                    continue;
                };
                out.push(id.clone());
                // Fell behind (a stalled runtime): carry on from now rather
                // than fire a burst to catch up.
                entry.1 = if next <= now { from_now } else { next };
            }
        }
        out
    }
}

/// Run the router's interval rules, if it has a rules engine.
pub(super) fn spawn(router: &Router, state: &Arc<RouterState>) {
    let Some(engine) = router.rules_engine().cloned() else {
        return;
    };
    let state = Arc::clone(state);
    let deliverer = router.deliverer();
    tokio::spawn(async move {
        let mut schedule = Schedule::default();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let actions = {
                let mut engine = engine.lock();
                let current = engine.interval_rules();
                let due = schedule.take_due(&current, Instant::now());
                due.iter()
                    .flat_map(|id| engine.evaluate_interval(id, |addr| state.get(addr)))
                    .collect::<Vec<_>>()
            };
            if !actions.is_empty() {
                deliverer.execute_rule_actions(actions);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(list: &[(&str, u64)]) -> Vec<(String, u64)> {
        list.iter().map(|(id, s)| (id.to_string(), *s)).collect()
    }

    #[test]
    fn a_rule_is_due_at_once_then_every_period() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let current = rules(&[("tick", 3)]);
        assert_eq!(schedule.take_due(&current, at(0)), ["tick"]);
        assert!(schedule.take_due(&current, at(1)).is_empty());
        assert!(schedule.take_due(&current, at(2)).is_empty());
        assert_eq!(schedule.take_due(&current, at(3)), ["tick"]);
        assert_eq!(schedule.take_due(&current, at(6)), ["tick"]);
    }

    #[test]
    fn a_changed_period_restarts_and_a_removed_rule_stops() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        assert_eq!(schedule.take_due(&rules(&[("a", 10)]), at(0)), ["a"]);
        assert_eq!(
            schedule.take_due(&rules(&[("a", 2)]), at(1)),
            ["a"],
            "new period"
        );
        assert_eq!(schedule.take_due(&rules(&[("a", 2)]), at(3)), ["a"]);
        assert!(schedule.take_due(&rules(&[]), at(5)).is_empty());
        assert_eq!(
            schedule.take_due(&rules(&[("a", 2)]), at(6)),
            ["a"],
            "added back"
        );
    }

    #[test]
    fn a_zero_period_never_runs_and_a_stall_does_not_burst() {
        let mut schedule = Schedule::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        assert!(schedule.take_due(&rules(&[("zero", 0)]), at(0)).is_empty());
        let current = rules(&[("a", 1)]);
        assert_eq!(schedule.take_due(&current, at(0)), ["a"]);
        assert_eq!(
            schedule.take_due(&current, at(10)),
            ["a"],
            "once, not ten times"
        );
        assert!(schedule.take_due(&current, at(10)).is_empty());
        assert_eq!(schedule.take_due(&current, at(11)), ["a"]);
    }

    #[test]
    fn a_period_past_any_clock_never_runs_and_stops_no_other() {
        let mut schedule = Schedule::default();
        let now = Instant::now();
        let current = rules(&[("huge", u64::MAX), ("a", 1)]);
        assert_eq!(schedule.take_due(&current, now), ["a"]);
        assert!(schedule.take_due(&current, now).is_empty());
    }
}
