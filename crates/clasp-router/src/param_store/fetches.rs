//! Which subjects a pod is fetching from the param buckets.
//!
//! A fetch reads a subject's values in rounds. However often a subject is
//! asked for while a round runs (clients subscribing and leaving in a loop,
//! a resync on top of a first subscribe), it gets at most one more round,
//! so the buckets see a bounded number of scans per subject.

use std::collections::HashMap;

/// Rounds in a row that may end with a bucket unread before the fetch
/// gives up until the subject is asked for again.
pub(super) const MAX_INCOMPLETE_ROUNDS: u32 = 3;

#[derive(Default)]
pub(super) struct Fetches {
    running: HashMap<String, Fetch>,
}

#[derive(Default)]
struct Fetch {
    /// Asked for again since the current round started.
    again: bool,
    /// Rounds in a row that ended with a bucket unread.
    incomplete: u32,
}

impl Fetches {
    /// Ask for `subject`. True if no fetch for it is running, so the
    /// caller starts one; otherwise the running one does one more round.
    pub(super) fn request(&mut self, subject: &str) -> bool {
        match self.running.get_mut(subject) {
            Some(fetch) => {
                fetch.again = true;
                false
            }
            None => {
                self.running.insert(subject.to_string(), Fetch::default());
                true
            }
        }
    }

    /// A round for `subject` ended, `complete` if every bucket answered.
    /// True if the fetch runs another round: it was asked for meanwhile,
    /// or the round was incomplete and the retries are not used up.
    /// Otherwise the fetch is over.
    pub(super) fn round_done(&mut self, subject: &str, complete: bool) -> bool {
        let Some(fetch) = self.running.get_mut(subject) else {
            return false;
        };
        fetch.incomplete = if complete { 0 } else { fetch.incomplete + 1 };
        let again = std::mem::take(&mut fetch.again);
        if again || (fetch.incomplete > 0 && fetch.incomplete < MAX_INCOMPLETE_ROUNDS) {
            return true;
        }
        self.running.remove(subject);
        false
    }

    #[cfg(test)]
    fn is_running(&self, subject: &str) -> bool {
        self.running.contains_key(subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_fetch_per_subject_and_one_more_round_however_often_asked() {
        let mut fetches = Fetches::default();
        assert!(fetches.request("a"));
        assert!(fetches.request("b"), "subjects are independent");
        for _ in 0..100 {
            assert!(!fetches.request("a"));
        }
        assert!(
            fetches.round_done("a", true),
            "one more round for the requests"
        );
        assert!(!fetches.round_done("a", true), "and no more");
        assert!(!fetches.is_running("a"));
        assert!(fetches.request("a"), "a later request starts a new fetch");
    }

    #[test]
    fn an_incomplete_round_is_retried_a_bounded_number_of_times() {
        let mut fetches = Fetches::default();
        assert!(fetches.request("a"));
        for _ in 1..MAX_INCOMPLETE_ROUNDS {
            assert!(fetches.round_done("a", false));
        }
        assert!(!fetches.round_done("a", false), "gives up");
        assert!(!fetches.is_running("a"));

        assert!(fetches.request("a"));
        assert!(fetches.round_done("a", false));
        assert!(!fetches.round_done("a", true), "a complete round ends it");
    }

    #[test]
    fn a_round_for_a_subject_not_running_does_nothing() {
        let mut fetches = Fetches::default();
        assert!(!fetches.round_done("a", false));
        assert!(!fetches.is_running("a"));
    }
}
