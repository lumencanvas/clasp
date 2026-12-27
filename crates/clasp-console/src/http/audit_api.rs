//! The audit log: read with filters, and saved as JSON Lines. Admins only.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::bundle::stamp;
use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::audit::{AuditEntry, AuditFilter};

/// The most a page shows.
const MOST_SHOWN: usize = 1000;
/// The longest text to find.
const MOST_FIND: usize = 200;

#[derive(Deserialize)]
pub(crate) struct AuditQuery {
    #[serde(default = "hundred")]
    limit: usize,
    actor: Option<String>,
    action: Option<String>,
    /// Seconds since the Unix epoch.
    since: Option<u64>,
    find: Option<String>,
}

fn hundred() -> usize {
    100
}

impl AuditQuery {
    fn filter(&self) -> Result<AuditFilter, ApiError> {
        let given = |text: &Option<String>| {
            text.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        let find = given(&self.find);
        if find.as_ref().is_some_and(|f| f.len() > MOST_FIND) {
            return Err(ApiError::bad("Find at most 200 characters."));
        }
        Ok(AuditFilter {
            actor: given(&self.actor),
            action: given(&self.action),
            since: self.since,
            find,
        })
    }

    /// The filter in words, for the audit entry an export makes.
    fn said(&self, filter: &AuditFilter) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(actor) = &filter.actor {
            parts.push(format!("by {actor}"));
        }
        if let Some(action) = &filter.action {
            parts.push(action.clone());
        }
        if let Some(since) = filter.since {
            parts.push(format!("since {since}"));
        }
        if let Some(find) = &filter.find {
            parts.push(format!("with \"{find}\""));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

#[derive(Serialize)]
pub(crate) struct AuditBody {
    entries: Vec<AuditEntry>,
    /// The whole log checks out.
    intact: bool,
    /// Where the chain breaks, if it does: the 1-based entry.
    broken_at: Option<usize>,
    /// Entries the filter lets through, of `total`.
    matching: usize,
    total: usize,
    /// Everyone and everything in the log, to filter by.
    actors: Vec<String>,
    actions: Vec<String>,
}

pub(crate) async fn audit(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<AuditQuery>,
) -> ApiResult<AuditBody> {
    caller.may(Action::ManagePeople)?;
    let filter = query.filter()?;
    let limit = query.limit.clamp(1, MOST_SHOWN);
    let page = blocking(move || state.accounts.audit().page(&filter, limit)).await?;
    Ok(Json(AuditBody {
        entries: page.entries,
        intact: page.intact.is_ok(),
        broken_at: page.intact.err(),
        matching: page.matching,
        total: page.total,
        actors: page.actors,
        actions: page.actions,
    }))
}

/// Every entry the filter lets through, oldest first, one JSON line each
/// as in the log file, with the hashes that chain them. Saving the log is
/// itself recorded.
pub(crate) async fn export(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<AuditQuery>,
) -> Result<impl IntoResponse, ApiError> {
    caller.may(Action::ManagePeople)?;
    let filter = query.filter()?;
    let said = query.said(&filter);
    let entries = {
        let state = state.clone();
        blocking(move || state.accounts.audit().matching(&filter)).await?
    };
    let mut text = String::new();
    for entry in &entries {
        let line = serde_json::to_string(entry)
            .map_err(|e| ApiError::bad(format!("The log could not be written: {e}")))?;
        text.push_str(&line);
        text.push('\n');
    }
    state.accounts.audit.record(
        &caller.user.name,
        "export-audit",
        &format!("{} entries", entries.len()),
        said,
        Some(caller.ip.to_string()),
    );
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = format!("clasp-audit-{}.jsonl", stamp(now));
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        text,
    ))
}
