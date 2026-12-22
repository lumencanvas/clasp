//! Matching cost: patterns with many `**` against long addresses must not
//! take time exponential in the number of `**`.

use super::*;
use clasp_core::limits::{MAX_DOUBLE_WILDCARDS, MAX_SEGMENTS};
use std::time::{Duration, Instant};

/// Run `f` on another thread and fail if it takes longer than `limit`.
/// The thread is left running on failure; the test process ends with it.
fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit)
        .unwrap_or_else(|_| panic!("took longer than {limit:?}"))
}

fn manager_with(patterns: &[String]) -> SubscriptionManager {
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
    manager
}

/// The worst case the address limits allow: every `**` a pattern may hold,
/// and an address of every segment it may have that matches all but the
/// last segment, so a backtracking matcher tries every way to split it.
#[test]
fn nested_double_wildcards_match_in_bounded_time() {
    let near_miss = format!("{}/z", "/**/a".repeat(MAX_DOUBLE_WILDCARDS));
    let mut address = "/a".repeat(MAX_SEGMENTS - 1);
    address.push_str("/y");
    let manager = manager_with(&[near_miss]);

    let start = Instant::now();
    let found = within(Duration::from_secs(2), move || {
        (0..100)
            .map(|_| manager.find_subscribers(&address, None).len())
            .sum::<usize>()
    });
    assert_eq!(found, 0);
    // Debug build, other tests running alongside: about 1 ms. The
    // backtracking matcher did not finish 100 of these in 2 s.
    let per_match = start.elapsed() / 100;
    assert!(
        per_match < Duration::from_millis(10),
        "one match took {per_match:?}"
    );
}

/// Removing a session's subscriptions costs what that session holds, not
/// what every session holds: a reconnect storm removes all of them.
///
/// Compared against a quarter of the sessions rather than against a fixed
/// time, so a loaded machine slows both sizes alike: linear removal takes
/// about 4 times as long for 4 times the sessions, quadratic about 16.
#[test]
fn removing_every_session_is_linear() {
    fn remove_all(sessions: usize) -> Duration {
        let manager = SubscriptionManager::new();
        for i in 0..sessions {
            let session = format!("s{i}");
            for (id, pattern) in [(1, format!("/room/{}/**", i % 100)), (2, format!("/u/{i}"))] {
                manager.add(
                    Subscription::new(id, session.clone(), &pattern, vec![], Default::default())
                        .unwrap(),
                );
            }
        }
        let (removed, took) = within(Duration::from_secs(10), move || {
            let start = Instant::now();
            let mut removed = 0;
            for i in 0..sessions {
                removed += manager.remove_session(&format!("s{i}")).len();
            }
            assert!(manager.is_empty());
            (removed, start.elapsed())
        });
        assert_eq!(removed, sessions * 2);
        took
    }

    const SESSIONS: usize = 20_000;
    // The fastest of three of each, so one stall does not decide it.
    let best = |n| (0..3).map(|_| remove_all(n)).min().unwrap();
    let small = best(SESSIONS / 4);
    let large = best(SESSIONS);
    assert!(
        large < small * 10 + Duration::from_millis(50),
        "removing {SESSIONS} sessions took {large:?}, a quarter of them {small:?}"
    );
}
