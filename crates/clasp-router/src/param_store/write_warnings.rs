//! Warnings for failed write-backs, a line per window instead of a line
//! per flush.
//!
//! A flush runs every 50 ms, so with NATS gone or a bucket without a
//! leader every flush fails and a line each was 20 a second per pod. The
//! first failed flush is logged when it happens; the ones after it within
//! [`WINDOW`] are counted, and the writer's tick logs one line for them
//! once the window is over.

use std::time::Instant;

use super::scan_warnings::WINDOW;

#[derive(Default)]
pub(super) struct WriteWarnings {
    /// When the last line was logged.
    logged_at: Option<Instant>,
    /// Failed flushes counted since then.
    flushes: usize,
    /// The most params one of them failed to write.
    most: usize,
    /// The first failed write among them.
    first: Option<String>,
}

impl WriteWarnings {
    /// A flush failed to write `count` params, `first` the first of them.
    /// The line to log now, if any.
    pub(super) fn record(&mut self, count: usize, first: String, now: Instant) -> Option<String> {
        if self.window_over(now) && self.flushes == 0 {
            self.logged_at = Some(now);
            return Some(format!(
                "Param write-back failed for {count} param(s), queued again (first: {first})"
            ));
        }
        self.flushes += 1;
        self.most = self.most.max(count);
        self.first.get_or_insert(first);
        self.due(now)
    }

    /// The line for the failed flushes counted, once the window is over.
    pub(super) fn due(&mut self, now: Instant) -> Option<String> {
        if self.flushes == 0 || !self.window_over(now) {
            return None;
        }
        let since = self
            .logged_at
            .map_or(WINDOW, |at| now.saturating_duration_since(at));
        let line = format!(
            "Param write-back failed in {} more flush(es) in the last {} s, up to {} param(s) each, queued again (first: {})",
            self.flushes,
            since.as_secs(),
            self.most,
            self.first.take().unwrap_or_default()
        );
        self.flushes = 0;
        self.most = 0;
        self.logged_at = Some(now);
        Some(line)
    }

    fn window_over(&self, now: Instant) -> bool {
        self.logged_at
            .is_none_or(|at| now.saturating_duration_since(at) >= WINDOW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_first_failed_flush_is_logged_and_the_rest_counted_into_one_line() {
        let mut warnings = WriteWarnings::default();
        let t0 = Instant::now();
        let first = warnings.record(3, "/a: down".into(), t0).unwrap();
        assert!(first.contains("for 3 param(s)"), "{first}");
        let ms = Duration::from_millis;
        assert_eq!(warnings.record(5, "/b: down".into(), t0 + ms(50)), None);
        assert_eq!(warnings.record(2, "/c: down".into(), t0 + ms(100)), None);
        assert_eq!(warnings.due(t0 + ms(150)), None);
        let line = warnings.due(t0 + WINDOW).unwrap();
        assert!(line.contains("2 more flush(es)"), "{line}");
        assert!(line.contains("up to 5 param(s)"), "{line}");
        assert!(line.contains("/b: down"), "{line}");
        assert_eq!(warnings.due(t0 + WINDOW * 2), None, "nothing more to say");
    }

    #[test]
    fn a_failure_after_a_quiet_window_is_logged_at_once() {
        let mut warnings = WriteWarnings::default();
        let t0 = Instant::now();
        assert!(warnings.record(1, "/a: down".into(), t0).is_some());
        assert!(warnings.record(1, "/a: down".into(), t0 + WINDOW).is_some());
    }
}
