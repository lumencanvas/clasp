//! How the federation leaf's link to its hub is doing, kept for the
//! console as the link changes: trying, connected, waiting to try again
//! or stopped, with the last problem, what the hub declared and how much
//! has come in.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Where the link is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Connected,
    /// Waiting to try again.
    Waiting,
    /// Given up: reconnecting is off or the attempts ran out.
    Stopped,
}

/// The link as it is now.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// The hub's address, credentials removed.
    pub hub: String,
    pub site_id: String,
    pub namespaces: Vec<String>,
    /// A token is given to the hub.
    pub token: bool,
    pub phase: Phase,
    /// When the link entered `phase`.
    pub since: SystemTime,
    /// Failed attempts since the link was last up.
    pub attempts: u32,
    /// Why the last attempt or link ended.
    pub problem: Option<String>,
    /// When the next attempt is, while waiting.
    pub retry_at: Option<SystemTime>,
    /// The hub's router id, once it has said.
    pub hub_id: Option<String>,
    pub hub_namespaces: Vec<String>,
    /// Patterns whose snapshot the hub finished sending.
    pub synced: Vec<String>,
    /// Writes and events received from the hub.
    pub received: u64,
    pub last_received: Option<SystemTime>,
}

/// The link's status, shared between the link's tasks and the console.
pub struct LinkStatus(Mutex<Snapshot>);

impl LinkStatus {
    pub fn new(hub: &str, site_id: &str, namespaces: &[String], token: bool) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Snapshot {
            hub: crate::config::redact_url(hub),
            site_id: site_id.to_string(),
            namespaces: namespaces.to_vec(),
            token,
            phase: Phase::Connecting,
            since: SystemTime::now(),
            attempts: 0,
            problem: None,
            retry_at: None,
            hub_id: None,
            hub_namespaces: Vec::new(),
            synced: Vec::new(),
            received: 0,
            last_received: None,
        })))
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0.lock().unwrap().clone()
    }

    fn with(&self, change: impl FnOnce(&mut Snapshot)) {
        change(&mut self.0.lock().unwrap());
    }

    fn enter(s: &mut Snapshot, phase: Phase) {
        if s.phase != phase {
            s.phase = phase;
            s.since = SystemTime::now();
        }
    }

    pub fn connecting(&self) {
        self.with(|s| {
            Self::enter(s, Phase::Connecting);
            s.retry_at = None;
        });
    }

    /// An attempt failed, or a link that was up ended, because of `problem`.
    pub fn ended(&self, problem: String) {
        self.with(|s| {
            s.attempts += 1;
            s.problem = Some(problem);
            s.hub_namespaces.clear();
            s.synced.clear();
        });
    }

    pub fn waiting(&self, delay: Duration) {
        self.with(|s| {
            Self::enter(s, Phase::Waiting);
            s.retry_at = Some(SystemTime::now() + delay);
        });
    }

    pub fn stopped(&self, why: String) {
        self.with(|s| {
            Self::enter(s, Phase::Stopped);
            s.retry_at = None;
            s.problem = Some(why);
        });
    }

    pub fn connected(&self, hub_id: String) {
        self.with(|s| {
            Self::enter(s, Phase::Connected);
            s.attempts = 0;
            s.problem = None;
            s.hub_id = Some(hub_id);
        });
    }

    pub fn hub_namespaces(&self, patterns: Vec<String>) {
        self.with(|s| s.hub_namespaces = patterns);
    }

    pub fn synced(&self, pattern: String) {
        self.with(|s| {
            if !s.synced.contains(&pattern) {
                s.synced.push(pattern);
            }
        });
    }

    pub fn received(&self) {
        self.with(|s| {
            s.received += 1;
            s.last_received = Some(SystemTime::now());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_goes_through_its_phases() {
        let link = LinkStatus::new(
            "ws://user:pw@hub:7330",
            "site-a",
            &["/site-a/**".into()],
            true,
        );
        let s = link.snapshot();
        assert_eq!(s.phase, Phase::Connecting);
        assert!(!s.hub.contains("pw"), "{}", s.hub);

        link.ended("connection refused".into());
        link.waiting(Duration::from_secs(5));
        let s = link.snapshot();
        assert_eq!((s.phase, s.attempts), (Phase::Waiting, 1));
        assert!(s.retry_at.is_some());

        link.connecting();
        link.connected("hub-1".into());
        link.hub_namespaces(vec!["/**".into()]);
        link.synced("/site-a/**".into());
        link.received();
        let s = link.snapshot();
        assert_eq!(s.phase, Phase::Connected);
        assert_eq!((s.attempts, s.problem.as_deref()), (0, None));
        assert_eq!(s.hub_id.as_deref(), Some("hub-1"));
        assert_eq!(s.received, 1);

        link.ended("hub closed the connection".into());
        let s = link.snapshot();
        assert!(s.synced.is_empty() && s.hub_namespaces.is_empty());
        link.stopped("reconnecting is off".into());
        assert_eq!(link.snapshot().phase, Phase::Stopped);
    }
}
