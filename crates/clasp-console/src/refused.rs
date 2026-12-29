//! Refusals over the Overview's windows. Each time the sampler runs it
//! reads the router's count by code and keeps what is new in one bucket
//! per code and minute, for a week. Like the rest of the history it lives
//! in memory, so a restart starts it again.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

use clasp_router::RefusalCount;

const KEEP_MINUTES: u64 = 7 * 24 * 60;
/// A bound for a relay refusing many codes at once.
const MOST_BUCKETS: usize = 100_000;

#[derive(Default)]
pub(crate) struct Refused {
    /// Each code's count at the last reading.
    last: Mutex<HashMap<u16, u64>>,
    /// Minute since the Unix epoch, code, refusals: oldest first.
    buckets: Mutex<VecDeque<(u64, u16, u64)>>,
}

impl Refused {
    /// Take in the router's counts as they are at `now`, in seconds since
    /// the Unix epoch. The first reading counts everything since the router
    /// started, which began with the console.
    pub(crate) fn read(&self, counts: &[RefusalCount], now: u64) {
        let minute = now / 60;
        let mut last = self.last.lock().unwrap();
        let mut buckets = self.buckets.lock().unwrap();
        for count in counts {
            let before = last.insert(count.code, count.count).unwrap_or(0);
            let new = count.count.saturating_sub(before);
            if new == 0 {
                continue;
            }
            let same = buckets
                .iter_mut()
                .rev()
                .take_while(|b| b.0 == minute)
                .find(|b| b.1 == count.code);
            match same {
                Some(bucket) => bucket.2 += new,
                None => buckets.push_back((minute, count.code, new)),
            }
        }
        while buckets
            .front()
            .is_some_and(|b| b.0 + KEEP_MINUTES < minute || buckets.len() > MOST_BUCKETS)
        {
            buckets.pop_front();
        }
    }

    /// Refusals by code in the `secs` before `now`, to the minute.
    pub(crate) fn window(&self, secs: u64, now: u64) -> BTreeMap<u16, u64> {
        let from = now.saturating_sub(secs) / 60;
        let mut out = BTreeMap::new();
        for (minute, code, n) in self.buckets.lock().unwrap().iter().rev() {
            if *minute < from {
                break;
            }
            *out.entry(*code).or_insert(0) += n;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(of: &[(u16, u64)]) -> Vec<RefusalCount> {
        of.iter()
            .map(|(code, count)| RefusalCount {
                code: *code,
                count: *count,
                last_message: String::new(),
            })
            .collect()
    }

    #[test]
    fn new_refusals_land_in_their_minute() {
        let refused = Refused::default();
        let start = 1_000_000 * 60;
        refused.read(&counts(&[(300, 2)]), start);
        refused.read(&counts(&[(300, 5), (301, 1)]), start + 5);
        refused.read(&counts(&[(300, 5), (301, 4)]), start + 3600);
        assert_eq!(
            refused.window(3600, start + 3600),
            BTreeMap::from([(300, 5), (301, 4)])
        );
        assert_eq!(refused.window(60, start + 3600), BTreeMap::from([(301, 3)]));
        assert_eq!(refused.buckets.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_week_is_kept() {
        let refused = Refused::default();
        refused.read(&counts(&[(429, 1)]), 0);
        refused.read(&counts(&[(429, 2)]), (KEEP_MINUTES + 2) * 60);
        assert_eq!(refused.buckets.lock().unwrap().len(), 1);
    }
}
