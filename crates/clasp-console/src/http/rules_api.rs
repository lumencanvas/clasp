//! Automations: the router's rules, live. A change applies to the running
//! engine at once and, when the host names its rules file, is written there
//! too in the documented format, so it is still in force after a restart.

use std::path::Path;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::Json;
use clasp_core::address::Pattern;
use clasp_rules::{render_rule, render_rules_file, Rule, RuleAction, Trigger};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;

#[derive(Serialize)]
pub(crate) struct RuleBody {
    id: String,
    /// The rule as the rules file spells it.
    rule: serde_json::Value,
    /// Things worth knowing before it fires.
    notes: Vec<String>,
    /// Times it fired since it was added or last changed.
    fired: u64,
    /// Seconds since it last fired.
    last_fired: Option<f64>,
}

#[derive(Serialize)]
pub(crate) struct RulesBody {
    /// The router runs a rules engine.
    available: bool,
    /// Where changes are kept, if anywhere.
    file: Option<String>,
    rules: Vec<RuleBody>,
}

/// The addresses a rule's actions write.
fn writes(rule: &Rule) -> impl Iterator<Item = &str> {
    rule.actions.iter().filter_map(|action| match action {
        RuleAction::Set { address, .. }
        | RuleAction::Publish { address, .. }
        | RuleAction::SetFromTrigger { address, .. } => Some(address.as_str()),
        RuleAction::Delay { .. } => None,
    })
}

/// What may surprise someone about `rule` among `all`: the engine never
/// starts a rule from another rule's write, an interval rule's included,
/// so a rule watching what another writes does not fire from it.
fn notes(rule: &Rule, all: &[Rule]) -> Vec<String> {
    let watched = match &rule.trigger {
        Trigger::OnChange { pattern } | Trigger::OnEvent { pattern } => pattern.as_str(),
        Trigger::OnThreshold { address, .. } => address.as_str(),
        Trigger::OnInterval { .. } => return Vec::new(),
    };
    let Ok(pattern) = Pattern::compile(watched) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for other in all {
        if other.id == rule.id {
            continue;
        }
        if let Some(address) = writes(other).find(|a| pattern.matches(a)) {
            out.push(format!(
                "{} writes {address}, which this rule watches, but a rule's write never \
                 starts another rule: this one fires only when a client changes it.",
                other.id
            ));
        }
    }
    out
}

fn body(
    rule: &Rule,
    all: &[Rule],
    fired: u64,
    last_fired: Option<std::time::Duration>,
) -> RuleBody {
    RuleBody {
        id: rule.id.clone(),
        rule: render_rule(rule),
        notes: notes(rule, all),
        fired,
        last_fired: last_fired.map(|d| d.as_secs_f64()),
    }
}

fn rules_error(e: clasp_rules::RulesError) -> ApiError {
    match e {
        clasp_rules::RulesError::NotFound(id) => {
            ApiError::new(StatusCode::NOT_FOUND, format!("There is no rule {id}."))
        }
        other => ApiError::bad(other.to_string()),
    }
}

/// One write of the rules file at a time, each of the rules as they are
/// when it starts, so the last write holds the last change.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Write every rule to the host's rules file, if it named one.
async fn keep(state: &Shared) -> Result<(), ApiError> {
    let Some(path) = state.rules_file.read().unwrap().clone() else {
        return Ok(());
    };
    let router = state.router.clone();
    blocking(move || {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let rules: Vec<Rule> = router.rules().into_iter().map(|r| r.rule).collect();
        write_beside(&path, render_rules_file(&rules).as_bytes())
    })
    .await?
    .map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The change is live but the rules file could not be written: {e}"),
        )
    })
}

/// Replace `path` in one step, keeping its permissions. Where that cannot
/// be done (a folder the relay may not write, or a file mounted on its own
/// into a container, which cannot be renamed over), write it in place.
fn write_beside(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("console-tmp");
    let swapped = std::fs::write(&temp, contents).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, path)
    });
    if swapped.is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&temp);
    std::fs::write(path, contents)
}

/// Whether every address `rule` reads or writes is one `caller` may: for
/// a developer, inside their namespaces.
fn reachable(caller: &Caller, rule: &Rule) -> bool {
    if caller.namespaces().is_none() {
        return true;
    }
    let trigger = match &rule.trigger {
        Trigger::OnChange { pattern } | Trigger::OnEvent { pattern } => {
            caller.may_pattern(pattern).is_ok()
        }
        Trigger::OnThreshold { address, .. } => caller.sees(address),
        Trigger::OnInterval { .. } => true,
    };
    trigger
        && rule.conditions.iter().all(|c| caller.sees(&c.address))
        && rule.actions.iter().all(|a| match a {
            RuleAction::Set { address, .. }
            | RuleAction::Publish { address, .. }
            | RuleAction::SetFromTrigger { address, .. } => caller.sees(address),
            RuleAction::Delay { .. } => true,
        })
}

/// Refuse a developer a rule that reaches outside their namespaces.
fn may_edit(caller: &Caller, state: &Shared, id: &str) -> Result<(), ApiError> {
    if caller.namespaces().is_none() {
        return Ok(());
    }
    match state.router.rules().into_iter().find(|r| r.rule.id == id) {
        Some(listed) if !reachable(caller, &listed.rule) => Err(outside_rule()),
        _ => Ok(()),
    }
}

fn outside_rule() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "That rule reaches outside where you work: a developer changes rules whose addresses are all inside their namespaces.",
    )
}

pub(crate) async fn list(State(state): State<Shared>, caller: Caller) -> ApiResult<RulesBody> {
    let file = state
        .rules_file
        .read()
        .unwrap()
        .as_ref()
        .map(|p| p.display().to_string());
    let listed = state.router.rules();
    let all: Vec<Rule> = listed.iter().map(|r| r.rule.clone()).collect();
    Ok(Json(RulesBody {
        available: state.router.has_rules(),
        file,
        rules: listed
            .iter()
            .filter(|r| reachable(&caller, &r.rule))
            .map(|r| body(&r.rule, &all, r.fired, r.last_fired))
            .collect(),
    }))
}

pub(crate) async fn put(
    State(state): State<Shared>,
    caller: Caller,
    Json(rule): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<RuleBody>), ApiError> {
    caller.may(Action::EditRules)?;
    // Read through the file parser, so a rule from the page is held to the
    // same format and checks as one in the file.
    let file = serde_json::json!({ "rules": [rule] });
    let mut parsed = clasp_rules::parse_rules_file(&file.to_string()).map_err(rules_error)?;
    let rule = parsed
        .pop()
        .ok_or_else(|| ApiError::bad("No rule was given."))?;
    if !reachable(&caller, &rule) {
        return Err(outside_rule());
    }
    may_edit(&caller, &state, &rule.id)?;
    let replaced = state.router.put_rule(rule.clone()).map_err(rules_error)?;
    let all: Vec<Rule> = state.router.rules().into_iter().map(|r| r.rule).collect();
    let shown = body(&rule, &all, 0, None);
    // Audited before the file is written: the change is live either way.
    state.accounts.audit.record(
        &caller.user.name,
        if replaced { "change-rule" } else { "add-rule" },
        &shown.id,
        Some(shown.rule.to_string().chars().take(300).collect()),
        Some(caller.ip.to_string()),
    );
    keep(&state).await?;
    let status = if replaced {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(shown)))
}

#[derive(Deserialize)]
pub(crate) struct Enabled {
    enabled: bool,
}

pub(crate) async fn enabled(
    State(state): State<Shared>,
    caller: Caller,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Enabled>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::EditRules)?;
    may_edit(&caller, &state, &id)?;
    state
        .router
        .set_rule_enabled(&id, body.enabled)
        .map_err(rules_error)?;
    state.accounts.audit.record(
        &caller.user.name,
        if body.enabled {
            "enable-rule"
        } else {
            "disable-rule"
        },
        &id,
        None,
        Some(caller.ip.to_string()),
    );
    keep(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remove(
    State(state): State<Shared>,
    caller: Caller,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::EditRules)?;
    may_edit(&caller, &state, &id)?;
    state.router.remove_rule(&id).map_err(rules_error)?;
    state.accounts.audit.record(
        &caller.user.name,
        "remove-rule",
        &id,
        None,
        Some(caller.ip.to_string()),
    );
    keep(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}
