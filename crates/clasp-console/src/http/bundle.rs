//! The support bundle: one JSON file with what someone helping with this
//! relay asks for first. Its version and settings (secrets hidden, as on
//! the Settings page), the checks run now, the clients falling behind or
//! refused (with their names and addresses), the warnings it logged
//! lately, the last hour's samples and its metrics when it records them.
//! Making one is an export, so it is for operators, and audited.

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::diagnostics_api::{body, host, run_checks};
use super::guard::Caller;
use super::{ApiError, Shared};
use crate::actions::Action;
use crate::history::Window;

pub(crate) async fn bundle(
    State(state): State<Shared>,
    caller: Caller,
) -> Result<Response, ApiError> {
    caller.may(Action::Export)?;
    let checks = run_checks(&state).await;
    let info = state.host.read().unwrap().clone();
    let stats = state.router.stats();
    let metrics = host(&state).and_then(|h| h.metrics());
    let now = crate::files::now();
    let document = json!({
        "bundle": 1,
        "made_at": now,
        "product": info.product,
        "version": info.version,
        "router": {
            "name": stats.name,
            "pod_id": stats.pod_id,
            "security": format!("{:?}", stats.security_mode).to_lowercase(),
            "sessions": stats.sessions,
            "max_sessions": stats.max_sessions,
            "subscriptions": stats.subscriptions,
            "params": stats.params,
            "signals": stats.signals,
            "clustered": stats.clustered,
        },
        "listeners": info.listeners,
        "features": info.features,
        "capabilities": info.capabilities,
        "settings": info.settings,
        "command_line": info.command_line,
        "notes": info.notes,
        "checks": checks,
        "diagnostics": body(&state, Window::Day),
        "last_hour": state.history.window(Window::Hour),
        "metrics": metrics,
    });
    let text = serde_json::to_string_pretty(&document)
        .map_err(|e| ApiError::bad(format!("The bundle could not be written: {e}")))?;
    state.accounts.audit.record(
        &caller.user.name,
        "support-bundle",
        &stats.pod_id,
        None,
        Some(caller.ip.to_string()),
    );
    let name = format!("clasp-support-{}.json", stamp(now));
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        text,
    )
        .into_response())
}

/// `2026-12-27-1530` for a time in seconds since the Unix epoch, in UTC.
pub(crate) fn stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let minutes = secs % 86_400 / 60;
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}-{:02}{:02}",
        minutes / 60,
        minutes % 60
    )
}

#[cfg(test)]
mod tests {
    use super::stamp;

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(stamp(0), "1970-01-01-0000");
        assert_eq!(stamp(1_798_385_400), "2026-12-27-1530");
        assert_eq!(stamp(951_782_400), "2000-02-29-0000");
    }
}
