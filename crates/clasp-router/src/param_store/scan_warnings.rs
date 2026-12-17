//! Warnings for bucket scans that missed a bucket, a line per window
//! instead of a line per subject.
//!
//! Every subject a pod holds is fetched again after the bus reconnects, so
//! with NATS slow to come back a pod with thousands of subjects failed
//! thousands of scans at once and logged a warning for each. The first
//! failure is still logged when it happens; the ones after it within
//! [`WINDOW`] are counted, and the writer's tick logs one line for them
//! once the window is over.

use std::time::{Duration, Instant};

/// How long after a scan warning the next failures are only counted.
pub(super) const WINDOW: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct ScanWarnings {
    /// When the last line was logged.
    logged_at: Option<Instant>,
    /// Failures counted since then.
    count: usize,
    /// The first of them, as a line would show it.
    first: Option<String>,
}

impl ScanWarnings {
    /// A scan for `subject` missed `missed` buckets with `error` as the
    /// first error. The line to log now, if any.
    pub(super) fn record(
        &mut self,
        subject: &str,
        missed: usize,
        error: &str,
        now: Instant,
    ) -> Option<String> {
        let detail = format!("{subject} missed {missed} bucket(s): {error}");
        if self.window_over(now) && self.count == 0 {
            self.logged_at = Some(now);
            return Some(format!("Param fetch for {detail}"));
        }
        self.count += 1;
        self.first.get_or_insert(detail);
        self.due(now)
    }

    /// The line for the failures counted, once the window is over.
    pub(super) fn due(&mut self, now: Instant) -> Option<String> {
        if self.count == 0 || !self.window_over(now) {
            return None;
        }
        let since = self
            .logged_at
            .map_or(WINDOW, |at| now.saturating_duration_since(at));
        let line = format!(
            "Param fetch missed buckets for {} more subject(s) in the last {} s (first: {})",
            self.count,
            since.as_secs(),
            self.first.take().unwrap_or_default()
        );
        self.count = 0;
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

    #[test]
    fn the_first_failure_is_logged_and_the_rest_counted_into_one_line() {
        let mut warnings = ScanWarnings::default();
        let t0 = Instant::now();
        let first = warnings.record("clasp.a.>", 1, "timed out", t0).unwrap();
        assert_eq!(
            first,
            "Param fetch for clasp.a.> missed 1 bucket(s): timed out"
        );
        for i in 0..5000 {
            let at = t0 + Duration::from_millis(i);
            assert_eq!(warnings.record(&format!("clasp.s{i}.>"), 2, "x", at), None);
        }
        assert_eq!(warnings.due(t0 + WINDOW - Duration::from_millis(1)), None);
        let line = warnings.due(t0 + WINDOW).unwrap();
        assert_eq!(
            line,
            "Param fetch missed buckets for 5000 more subject(s) in the last 10 s \
             (first: clasp.s0.> missed 2 bucket(s): x)"
        );
        assert_eq!(warnings.due(t0 + WINDOW * 3), None, "nothing left to log");
    }

    #[test]
    fn a_failure_after_a_quiet_window_is_logged_on_its_own() {
        let mut warnings = ScanWarnings::default();
        let t0 = Instant::now();
        assert!(warnings.record("clasp.a.>", 1, "e", t0).is_some());
        let later = t0 + WINDOW * 2;
        let line = warnings.record("clasp.b.>", 1, "e", later).unwrap();
        assert!(line.starts_with("Param fetch for clasp.b.>"), "{line}");
    }

    #[test]
    fn a_failure_after_the_window_with_failures_counted_logs_the_summary() {
        let mut warnings = ScanWarnings::default();
        let t0 = Instant::now();
        warnings.record("clasp.a.>", 1, "e", t0);
        warnings.record("clasp.b.>", 1, "e", t0 + Duration::from_secs(1));
        let line = warnings.record("clasp.c.>", 1, "e", t0 + WINDOW).unwrap();
        assert!(line.contains("for 2 more subject(s)"), "{line}");
        assert!(line.contains("first: clasp.b.>"), "{line}");
    }
}
