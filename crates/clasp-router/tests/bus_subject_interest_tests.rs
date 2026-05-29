//! Authoritative superset check for the CLASP-pattern to NATS-subject mapping.
//!
//! `clasp-bus` tests the mapping against a trie-faithful *reference* matcher,
//! but cannot depend on `clasp-router` to use the real one. This test closes
//! that gap: for representative patterns it drives the actual
//! `SubscriptionManager` (the authority for delivery) and asserts that every
//! address the router would deliver is covered by at least one NATS subject the
//! pod subscribes to via `subscribe_interest`. A missed subject here would be a
//! lost cross-pod delivery.

use clasp_bus::{publish_subject, subscribe_interest, DEFAULT_SUBJECT_ROOT};
use clasp_core::address::Address;
use clasp_core::SubscribeOptions;
use clasp_router::subscription::{Subscription, SubscriptionManager};

/// NATS subject match: `*` matches one token, `>` matches one or more trailing.
fn nats_matches(subscription: &str, subject: &str) -> bool {
    let sub: Vec<&str> = subscription.split('.').collect();
    let subj: Vec<&str> = subject.split('.').collect();
    let mut i = 0;
    while i < sub.len() {
        if sub[i] == ">" {
            return subj.len() > i;
        }
        if i >= subj.len() {
            return false;
        }
        if sub[i] != "*" && sub[i] != subj[i] {
            return false;
        }
        i += 1;
    }
    i == subj.len()
}

#[test]
fn bus_interest_is_a_superset_of_router_delivery() {
    let patterns = [
        "/room/**",
        "/room/*/msg",
        "/**",
        "/a/b",
        "/zone5*/x",
        "/a/**/**",
        "/a/b/**/**",
        "/lumen/**/opacity",
        "/midi/*/cc/*",
    ];
    let addresses = [
        "/room",
        "/room/1",
        "/room/1/msg",
        "/room/1/other",
        "/a",
        "/a/b",
        "/a/b/c",
        "/a/b/c/d",
        "/zone5/x",
        "/zone51/x",
        "/zone/x",
        "/lumen/opacity",
        "/lumen/x/opacity",
        "/midi/dev/cc/74",
    ];

    for p in patterns {
        let manager = SubscriptionManager::new();
        manager.add(
            Subscription::new(1, "s".to_string(), p, vec![], SubscribeOptions::default()).unwrap(),
        );
        let interest = subscribe_interest(DEFAULT_SUBJECT_ROOT, &Address::parse(p).unwrap());

        for a in addresses {
            let delivered = manager.find_subscribers(a, None).contains(&"s".to_string());
            let subject = publish_subject(DEFAULT_SUBJECT_ROOT, &Address::parse(a).unwrap());
            let covered = interest.subjects.iter().any(|s| nats_matches(s, &subject));

            if delivered {
                assert!(
                    covered,
                    "router delivers pattern {p} <- address {a}, but no bus subject in {:?} covers subject {subject}",
                    interest.subjects
                );
            }
        }
    }
}
