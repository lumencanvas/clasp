//! Delivery against `glob_match` with many subscriptions in one trie, so
//! shared branches and the matcher's deduplication are exercised: random
//! patterns of up to seven segments (literals, `*`, `**`, partial
//! wildcards) and random addresses of up to eight.

use super::*;
use clasp_core::address::glob_match;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn path(rng: &mut Rng, alphabet: &[&str], max: usize) -> String {
    let len = 1 + rng.below(max);
    (0..len)
        .map(|_| format!("/{}", alphabet[rng.below(alphabet.len())]))
        .collect()
}

#[test]
fn delivery_with_many_subscriptions_matches_glob_match() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut wrong = Vec::new();
    for round in 0..200 {
        let patterns: Vec<String> = (0..40)
            .map(|_| path(&mut rng, &["a", "b", "*", "**", "a*", "*b"], 7))
            .collect();
        let manager = SubscriptionManager::new();
        for (i, pattern) in patterns.iter().enumerate() {
            manager.add(
                Subscription::new(
                    i as u32,
                    format!("s{i}"),
                    pattern,
                    vec![],
                    Default::default(),
                )
                .unwrap(),
            );
        }
        for _ in 0..50 {
            let address = path(&mut rng, &["a", "b", "ab", "ba"], 8);
            let mut delivered: Vec<String> = manager.find_subscribers(&address, None);
            delivered.sort();
            let mut expected: Vec<String> = patterns
                .iter()
                .enumerate()
                .filter(|(_, p)| glob_match(p, &address))
                .map(|(i, _)| format!("s{i}"))
                .collect();
            expected.sort();
            if delivered != expected {
                wrong.push(format!(
                    "round {round}, {address}: delivered {delivered:?}, expected {expected:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(10)]);
}

/// Every pattern over `a` and `*` of six segments matches `/a/a/a/a/a/a`,
/// so 64 states are active at the last step: past the linear scan, on the
/// matcher's hash set. A `**` in front of each doubles them.
#[test]
fn a_wide_set_of_active_states_delivers_each_subscriber_once() {
    let manager = SubscriptionManager::new();
    let mut expected = Vec::new();
    for bits in 0..64u32 {
        let shape: String = (0..6)
            .map(|i| if bits & (1 << i) == 0 { "/a" } else { "/*" })
            .collect();
        for (k, pattern) in [shape.clone(), format!("/**{shape}")].iter().enumerate() {
            let session = format!("s{bits}-{k}");
            manager.add(
                Subscription::new(1, session.clone(), pattern, vec![], Default::default()).unwrap(),
            );
            expected.push(session);
        }
    }
    let mut delivered = manager.find_subscribers("/a/a/a/a/a/a", None);
    delivered.sort();
    expected.sort();
    assert_eq!(delivered, expected);
    // A last segment `b` leaves the 32 shapes ending in `*`, each with and
    // without the leading `**`.
    assert_eq!(manager.find_subscribers("/a/a/a/a/a/b", None).len(), 64);
}
