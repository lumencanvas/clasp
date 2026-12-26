//! Slows down password guessing from one address: each sign-in attempt
//! counts before any work is done, and a successful one is given back, so
//! after [`FAILURES_ALLOWED`] failures within [`WINDOW`] that address is
//! refused until the window passes, however many attempts it sends at
//! once. Each account also locks after
//! [`LOCK_AFTER`](crate::users::LOCK_AFTER) failures in a row, wherever
//! they come from.
//!
//! IPv6 addresses count by their /64, the block one machine is usually
//! given, so an attacker cannot get fresh attempts by moving through it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const WINDOW: Duration = Duration::from_secs(15 * 60);
pub const FAILURES_ALLOWED: u32 = 10;

#[derive(Default)]
pub struct Throttle {
    attempts: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

/// The address attempts from `ip` are counted under.
fn key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
        v4 => v4,
    }
}

impl Throttle {
    /// Count an attempt from `ip`. Refused, with how long to wait, when
    /// `ip` has used up its attempts.
    pub fn attempt(&self, ip: IpAddr) -> Result<(), Duration> {
        let mut map = self.attempts.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, (_, since)| since.elapsed() < WINDOW);
        }
        let entry = map.entry(key(ip)).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= WINDOW {
            *entry = (0, Instant::now());
        }
        if entry.0 >= FAILURES_ALLOWED {
            return Err(WINDOW - entry.1.elapsed());
        }
        entry.0 += 1;
        Ok(())
    }

    /// The attempt succeeded, or failed for a reason that was not a guess:
    /// it does not count against `ip`.
    pub fn refund(&self, ip: IpAddr) {
        if let Some(entry) = self.attempts.lock().unwrap().get_mut(&key(ip)) {
            entry.0 = entry.0.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_waits_after_too_many_failures() {
        let throttle = Throttle::default();
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        for _ in 0..FAILURES_ALLOWED {
            assert!(throttle.attempt(ip).is_ok());
        }
        assert!(throttle.attempt(ip).is_err());
        assert!(throttle.attempt("10.0.0.10".parse().unwrap()).is_ok());
    }

    #[test]
    fn a_success_gives_back_only_its_own_attempt() {
        let throttle = Throttle::default();
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        for _ in 0..FAILURES_ALLOWED - 1 {
            throttle.attempt(ip).unwrap();
        }
        // A good sign-in of one's own does not clear the guesses before it.
        throttle.attempt(ip).unwrap();
        throttle.refund(ip);
        throttle.attempt(ip).unwrap();
        assert!(throttle.attempt(ip).is_err());
    }

    #[test]
    fn ipv6_counts_by_its_64_and_mapped_v4_as_v4() {
        let throttle = Throttle::default();
        for i in 0..FAILURES_ALLOWED {
            let ip: IpAddr = format!("2001:db8:1:2::{:x}", i + 1).parse().unwrap();
            throttle.attempt(ip).unwrap();
        }
        assert!(throttle
            .attempt("2001:db8:1:2:ffff::9".parse().unwrap())
            .is_err());
        assert!(throttle.attempt("2001:db8:1:3::1".parse().unwrap()).is_ok());
        assert_eq!(
            key("::ffff:10.0.0.9".parse().unwrap()),
            "10.0.0.9".parse::<IpAddr>().unwrap()
        );
    }
}
