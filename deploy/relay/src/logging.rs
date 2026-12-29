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
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{reload, EnvFilter};

/// Lines held for the writer thread before new ones are dropped.
const QUEUE_LINES: usize = 65_536;

/// How often dropped lines are reported.
const REPORT_EVERY: Duration = Duration::from_secs(30);

/// Dependencies whose warnings are about one client each, so a line per
/// connection: rustls warns about a client that sends an IP address as its
/// server name, as many tools do. Errors still show. A `RUST_LOG` that names
/// one of them keeps its own level.
const QUIET: &[(&str, &str)] = &[("rustls", "rustls=error")];

/// `filter` with [`QUIET`]'s directives added, except for those `filter`
/// already names.
pub fn quiet_dependencies(filter: EnvFilter) -> EnvFilter {
    let text = filter.to_string();
    QUIET
        .iter()
        .filter(|(target, _)| !text.contains(target))
        .fold(filter, |filter, (_, directive)| match directive.parse() {
            Ok(directive) => filter.add_directive(directive),
            Err(_) => filter,
        })
}

/// Set up the global subscriber. Keep the guard until exit: dropping it
/// flushes what is queued. The filter can be changed while the relay runs,
/// and warnings are kept for the console (see [`crate::log_control`]).
pub fn init(filter: EnvFilter, json: bool) -> (WorkerGuard, ErrorCounter) {
    let (writer, guard) = NonBlockingBuilder::default()
        .lossy(true)
        .buffered_lines_limit(QUEUE_LINES)
        .finish(std::io::stdout());
    let dropped = writer.error_counter();
    let started = filter.to_string();
    let (filter, handle) = reload::Layer::new(filter);
    let text = (!json).then(|| tracing_subscriber::fmt::layer().with_writer(writer.clone()));
    let structured = json.then(|| tracing_subscriber::fmt::layer().json().with_writer(writer));
    tracing_subscriber::registry()
        .with(filter)
        .with(crate::log_control::Recent)
        .with(text)
        .with(structured)
        .init();
    crate::log_control::install(handle, started, dropped.clone());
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

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
