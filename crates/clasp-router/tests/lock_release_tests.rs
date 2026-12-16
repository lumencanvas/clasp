//! A session's param locks end with the session.

#[path = "support/raw_set.rs"]
mod raw_set;

use clasp_core::{Message, SetMessage, Value};
use clasp_test_utils::{wait_for, TestRouter};
use raw_set::raw_set;
use std::time::Duration;

const ADDRESS: &str = "/fixture/1/dimmer";
const WAIT: Duration = Duration::from_secs(5);

fn set(value: i64, lock: bool) -> Message {
    Message::Set(SetMessage {
        address: ADDRESS.to_string(),
        value: Value::Int(value),
        revision: None,
        lock,
        unlock: false,
        ttl: None,
    })
}

/// Whether a write from a new session is taken within [`WAIT`].
async fn writable(router: &TestRouter) -> bool {
    wait_for(
        || async { raw_set(&router.url(), &set(9, false)).await.is_ok() },
        Duration::from_millis(50),
        WAIT,
    )
    .await
}

/// A client that locks a param and goes away, as one whose network drops
/// does, leaves it writable: by anyone, and by its own next session, which
/// is a new session and could not unlock it.
#[tokio::test]
async fn a_lock_ends_with_its_session() {
    let router = TestRouter::start().await;
    let holder = router.connect_client().await.unwrap();
    holder.set_locked(ADDRESS, 1).await.unwrap();
    let refused = wait_for(
        || async { raw_set(&router.url(), &set(2, false)).await == Err(401) },
        Duration::from_millis(20),
        WAIT,
    )
    .await;
    assert!(refused, "a live holder's lock keeps others out");

    assert_eq!(raw_set(&router.url(), &set(3, true)).await, Err(401));
    holder.set_unlocked(ADDRESS, 4).await.unwrap();
    assert!(writable(&router).await, "unlocked by its holder");

    // Locked by a session that then closes its connection.
    assert_eq!(raw_set(&router.url(), &set(5, true)).await, Ok(()));
    assert!(writable(&router).await, "the lock outlived its session");
}
