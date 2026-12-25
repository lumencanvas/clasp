//! Slows down password guessing from one address: after
//! [`FAILURES_ALLOWED`] failed sign-ins within [`WINDOW`], that address is
//! refused until the window passes. Each account also locks after
//! [`LOCK_AFTER`](crate::users::LOCK_AFTER) failures in a row, wherever
//! they come from.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const WINDOW: Duration = Duration::from_secs(15 * 60);
pub const FAILURES_ALLOWED: u32 = 10;

#[derive(Default)]
pub struct Throttle {
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

impl Throttle {
    /// How long `ip` must wait before trying again, if it must.
    pub fn wait(&self, ip: IpAddr) -> Option<Duration> {
        let map = self.failures.lock().unwrap();
        let (count, since) = map.get(&ip)?;
        let elapsed = since.elapsed();
        (*count >= FAILURES_ALLOWED && elapsed < WINDOW).then(|| WINDOW - elapsed)
    }

    pub fn failed(&self, ip: IpAddr) {
        let mut map = self.failures.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, (_, since)| since.elapsed() < WINDOW);
        }
        let entry = map.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= WINDOW {
            *entry = (0, Instant::now());
        }
        entry.0 += 1;
    }

    pub fn succeeded(&self, ip: IpAddr) {
        self.failures.lock().unwrap().remove(&ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_waits_after_too_many_failures() {
        let throttle = Throttle::default();
        let ip: IpAddr = "10.0.0.9".parse().unwrap();
        for _ in 0..FAILURES_ALLOWED - 1 {
            throttle.failed(ip);
        }
        assert!(throttle.wait(ip).is_none());
        throttle.failed(ip);
        assert!(throttle.wait(ip).is_some());
        assert!(throttle.wait("10.0.0.10".parse().unwrap()).is_none());
        throttle.succeeded(ip);
        assert!(throttle.wait(ip).is_none());
    }
}
