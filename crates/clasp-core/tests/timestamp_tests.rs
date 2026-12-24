//! Unix timestamps from tokens become `SystemTime`s without panicking.

use clasp_core::security::from_unix_timestamp;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[test]
fn an_ordinary_timestamp_is_exact() {
    assert_eq!(
        from_unix_timestamp(1_700_000_000),
        UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    );
}

/// A token can carry any u64 as its expiry. Adding that to the epoch
/// overflowed `SystemTime` and panicked.
#[test]
fn the_largest_timestamp_is_far_in_the_future() {
    let far = from_unix_timestamp(u64::MAX);
    assert!(far > SystemTime::now() + Duration::from_secs(1_000 * 365 * 24 * 3600));
}
