//! Recent changes for the Overview: what people did through the console,
//! newest first. Sign-ins and failed sign-ins are left out, and so are the
//! addresses they came from; the full log is on the People page, for
//! admins.

use axum::extract::State;
use axum::Json;
use serde::Serialize;

use super::guard::Caller;
use super::{blocking, ApiResult, Shared};
use crate::actions::Action;

const SHOWN: usize = 8;
/// How far back to look for that many changes among sign-ins.
const SCANNED: usize = 400;

#[derive(Serialize)]
pub(crate) struct Change {
    at: u64,
    actor: String,
    action: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ChangesBody {
    changes: Vec<Change>,
}

/// Signing in and saving the log or a bundle read; the audit log keeps
/// them, Recent changes does not.
pub(crate) fn is_change(action: &str) -> bool {
    !matches!(
        action,
        "sign-in" | "sign-in-failed" | "export-audit" | "support-bundle"
    )
}

pub(crate) async fn changes(State(state): State<Shared>, caller: Caller) -> ApiResult<ChangesBody> {
    caller.may(Action::SeeChanges)?;
    let changes = blocking(move || {
        state
            .accounts
            .audit()
            .recent(SCANNED)
            .into_iter()
            .filter(|e| is_change(&e.action))
            .take(SHOWN)
            .map(|e| Change {
                at: e.at,
                actor: e.actor,
                action: e.action,
                target: e.target,
                detail: e.detail,
            })
            .collect()
    })
    .await?;
    Ok(Json(ChangesBody { changes }))
}
