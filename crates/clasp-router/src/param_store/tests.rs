use super::bucket_ttl;
use clasp_core::Ttl;
use std::time::Duration;

const HOUR: Option<Duration> = Some(Duration::from_secs(3600));

#[test]
fn a_sets_own_ttl_comes_first() {
    let secs = |n| Some(Duration::from_secs(n));
    assert_eq!(bucket_ttl(Some(Ttl::Absolute(5)), None, HOUR), secs(5));
    assert_eq!(
        bucket_ttl(Some(Ttl::Sliding(7)), Some(Ttl::Absolute(5)), HOUR),
        secs(7)
    );
    assert_eq!(
        bucket_ttl(Some(Ttl::Never), Some(Ttl::Absolute(5)), HOUR),
        None
    );
}

#[test]
fn without_one_the_params_held_ttl_then_the_default_applies() {
    let secs = |n| Some(Duration::from_secs(n));
    assert_eq!(bucket_ttl(None, Some(Ttl::Sliding(9)), HOUR), secs(9));
    assert_eq!(bucket_ttl(None, Some(Ttl::Never), HOUR), None);
    assert_eq!(bucket_ttl(None, None, HOUR), HOUR);
    assert_eq!(bucket_ttl(None, None, None), None);
}

#[test]
fn zero_seconds_is_the_shortest_ttl_nats_takes() {
    let one = Some(Duration::from_secs(1));
    assert_eq!(bucket_ttl(Some(Ttl::Absolute(0)), None, HOUR), one);
    assert_eq!(bucket_ttl(None, Some(Ttl::Sliding(0)), None), one);
}
