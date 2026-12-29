//! The log filter, changed while the relay runs, and the warnings and
//! errors it logged lately, for the console's Diagnostics page.
//!
//! A change lasts until the relay restarts: the filter it starts with
//! comes from `RUST_LOG` or `--verbose`. The warnings are kept in memory,
//! the newest 200; the log itself has all of them.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_appender::non_blocking::ErrorCounter;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::{reload, EnvFilter, Registry};

/// Warnings and errors kept.
const KEEP: usize = 200;
/// Longest message kept, in bytes.
const LONGEST: usize = 2000;

/// One warning or error.
#[derive(Clone, Debug)]
pub struct Logged {
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    /// `WARN` or `ERROR`.
    pub level: &'static str,
    pub target: String,
    pub message: String,
}

struct Control {
    filter: reload::Handle<EnvFilter, Registry>,
    started: String,
    dropped: ErrorCounter,
}

static CONTROL: OnceLock<Control> = OnceLock::new();
static RECENT: Mutex<VecDeque<Logged>> = Mutex::new(VecDeque::new());

/// Called once by [`crate::logging::init`].
pub(crate) fn install(
    filter: reload::Handle<EnvFilter, Registry>,
    started: String,
    dropped: ErrorCounter,
) {
    let _ = CONTROL.set(Control {
        filter,
        started,
        dropped,
    });
}

/// The filter in effect and the one the relay started with, when the
/// relay set up its own logging (not when it runs inside another program).
pub fn filters() -> Option<(String, String)> {
    let control = CONTROL.get()?;
    let current = control.filter.with_current(|f| f.to_string()).ok()?;
    Some((current, control.started.clone()))
}

/// Use `text`, spelled as `RUST_LOG` is, until the relay restarts.
pub fn set(text: &str) -> Result<(String, String), String> {
    let control = CONTROL
        .get()
        .ok_or("The relay's logging is set up by the program it runs in.")?;
    let filter = EnvFilter::builder()
        .parse(text)
        .map_err(|e| format!("That is not a log filter: {e}"))?;
    let filter = crate::logging::quiet_dependencies(filter);
    control
        .filter
        .reload(filter)
        .map_err(|e| format!("The filter could not be changed: {e}"))?;
    filters().ok_or_else(|| "The filter could not be read back.".into())
}

/// Log lines dropped because whatever reads the relay's output fell
/// behind.
pub fn dropped_lines() -> Option<usize> {
    Some(CONTROL.get()?.dropped.dropped_lines())
}

/// The warnings and errors kept, newest first.
pub fn recent() -> Vec<Logged> {
    RECENT.lock().unwrap().iter().cloned().collect()
}

fn keep(logged: Logged) {
    let mut recent = RECENT.lock().unwrap();
    if recent.len() == KEEP {
        recent.pop_back();
    }
    recent.push_front(logged);
}

/// The layer that keeps warnings and errors. Below the filter, so it sees
/// what the log shows.
pub(crate) struct Recent;

impl<S: Subscriber> Layer<S> for Recent {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        // More verbose levels are greater: this keeps WARN and ERROR.
        if *meta.level() > Level::WARN {
            return;
        }
        let mut text = Text::default();
        event.record(&mut text);
        let mut message = text.message;
        if !text.fields.is_empty() {
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&text.fields);
        }
        if message.len() > LONGEST {
            let mut cut = LONGEST;
            while !message.is_char_boundary(cut) {
                cut -= 1;
            }
            message.truncate(cut);
        }
        keep(Logged {
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            level: if *meta.level() == Level::ERROR {
                "ERROR"
            } else {
                "WARN"
            },
            target: meta.target().to_string(),
            message,
        });
    }
}

/// An event's message, and its other fields as `key=value`.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Visit for Text {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            self.field(field, format_args!("{value}"));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            self.field(field, format_args!("{value:?}"));
        }
    }
}

impl Text {
    fn field(&mut self, field: &Field, value: std::fmt::Arguments<'_>) {
        if !self.fields.is_empty() {
            self.fields.push(' ');
        }
        let _ = write!(self.fields, "{}={value}", field.name());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn warnings_and_errors_are_kept_with_their_fields() {
        let subscriber = tracing_subscriber::registry().with(Recent);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("not kept");
            tracing::warn!(session = "s-1", "slow client");
            tracing::error!("disk full");
        });
        let recent = recent();
        let mine: Vec<_> = recent
            .iter()
            .filter(|l| l.target.ends_with("log_control::tests"))
            .collect();
        assert_eq!(mine.len(), 2, "{recent:?}");
        assert_eq!(
            (mine[0].level, mine[0].message.as_str()),
            ("ERROR", "disk full")
        );
        assert_eq!(mine[1].message, "slow client session=s-1");
    }
}
