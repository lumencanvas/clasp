//! Logging that never stalls the relay.
//!
//! Log lines go to standard output through a bounded queue drained by a
//! thread of their own. With a plain `fmt()` subscriber every line is a
//! blocking write: when what reads standard output falls behind (journald,
//! Docker's log driver), the write blocks the tokio worker that logged, and
//! on a one-CPU droplet that stalled handshakes until clients timed out.
//! Now a full queue drops lines instead, and the relay says how many.

use std::time::Duration;

use tracing_appender::non_blocking::{ErrorCounter, NonBlockingBuilder, WorkerGuard};
use tracing_subscriber::EnvFilter;

/// Lines held for the writer thread before new ones are dropped.
const QUEUE_LINES: usize = 65_536;

/// How often dropped lines are reported.
const REPORT_EVERY: Duration = Duration::from_secs(30);

/// Set up the global subscriber. Keep the guard until exit: dropping it
/// flushes what is queued.
pub fn init(filter: EnvFilter, json: bool) -> (WorkerGuard, ErrorCounter) {
    let (writer, guard) = NonBlockingBuilder::default()
        .lossy(true)
        .buffered_lines_limit(QUEUE_LINES)
        .finish(std::io::stdout());
    let dropped = writer.error_counter();
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
    (guard, dropped)
}

/// Warn, at most every 30 s, when lines were dropped since the last report.
pub fn report_dropped(dropped: ErrorCounter) {
    tokio::spawn(async move {
        let mut reported = 0;
        loop {
            tokio::time::sleep(REPORT_EVERY).await;
            let now = dropped.dropped_lines();
            if now > reported {
                tracing::warn!(
                    "{} log lines dropped: whatever reads the relay's output is slower than it logs",
                    now - reported
                );
                reported = now;
            }
        }
    });
}
