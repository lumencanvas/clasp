//! The egress oracle: checks a frame on its way to a session against the
//! two rules in [`policy`](super::policy), independently of the code that
//! decided to send it.
//!
//! [`check`] decodes nothing and trusts nothing the delivery path computed:
//! it walks every address and value in the message and asks the session's
//! scopes and the application filter about each one directly. It never uses
//! [`SnapshotFilter::classify`], so a wrong classification is caught too.
//!
//! In the router's own tests, and in any build with the `egress-oracle`
//! feature, every frame a session's outbox writes is checked (see
//! `Outbox`), and a violation aborts the process after printing it, so no
//! test can pass while a frame leaks, even from a spawned task.
//!
//! The check reads state when it runs, a moment after the delivery path
//! decided. A rule that depends on state (membership, ownership) can change
//! its answer in between if another connection writes that state at the
//! same time, and the oracle then reports a frame that was allowed when it
//! was admitted. Tests that run the oracle change such state only while no
//! other traffic is in flight.

use clasp_core::{Message, ParamValue, Value};

use super::policy::{may_read, SnapshotFilter};
use crate::{session::Session, state::RouterState};

/// Everything in `message` that `session` may not be sent, one line each.
/// Empty when the frame is allowed.
pub fn check(
    message: &Message,
    session: &Session,
    filter: Option<&dyn SnapshotFilter>,
    state: &RouterState,
) -> Vec<String> {
    let mut items = Vec::new();
    collect(message, &mut items);
    let mut violations = Vec::new();
    for (kind, address, value) in items {
        if !may_read(session, address) {
            violations.push(format!(
                "{kind} at {address}: session {} holds no read scope for it",
                session.id
            ));
            continue;
        }
        let Some(filter) = filter else {
            continue;
        };
        let probe = value.cloned().unwrap_or(Value::Null);
        let param = ParamValue {
            address: address.to_string(),
            value: probe.clone(),
            revision: 0,
            writer: None,
            timestamp: None,
        };
        match filter.filter_snapshot(vec![param], session, state).pop() {
            None => violations.push(format!(
                "{kind} at {address}: hidden from session {} (subject {:?}) by the policy",
                session.id, session.subject
            )),
            Some(kept) if value.is_some() && kept.value != probe => violations.push(format!(
                "{kind} at {address}: value not redacted for session {}: sent {:?}, policy allows {:?}",
                session.id, probe, kept.value
            )),
            Some(_) => {}
        }
    }
    violations
}

/// Every (kind, address, value) the message carries to a client. A value
/// of `None` means the address alone is disclosed.
fn collect<'a>(message: &'a Message, out: &mut Vec<(&'static str, &'a str, Option<&'a Value>)>) {
    match message {
        Message::Set(set) => out.push(("SET", &set.address, Some(&set.value))),
        Message::Publish(publish) => collect_publish("PUBLISH", publish, out),
        Message::Logged(logged) => collect_publish("LOGGED", &logged.publish, out),
        Message::Snapshot(snapshot) => {
            for param in &snapshot.params {
                out.push(("SNAPSHOT", &param.address, Some(&param.value)));
            }
        }
        Message::Bundle(bundle) => {
            for inner in &bundle.messages {
                collect(inner, out);
            }
        }
        Message::Result(result) => {
            for signal in &result.signals {
                out.push(("RESULT", &signal.address, None));
            }
        }
        Message::FederationSync(sync) => {
            for address in sync.revisions.keys() {
                out.push(("FEDERATION_SYNC", address, None));
            }
        }
        _ => {}
    }
}

fn collect_publish<'a>(
    kind: &'static str,
    publish: &'a clasp_core::PublishMessage,
    out: &mut Vec<(&'static str, &'a str, Option<&'a Value>)>,
) {
    match (&publish.value, &publish.payload) {
        (None, None) => out.push((kind, &publish.address, None)),
        (value, payload) => {
            if let Some(value) = value {
                out.push((kind, &publish.address, Some(value)));
            }
            if let Some(payload) = payload {
                out.push((kind, &publish.address, Some(payload)));
            }
        }
    }
}

/// Stop the process if `message` holds anything `session` may not see.
///
/// A leak found from a spawned task must not be lost with the task, so this
/// aborts after printing what it found rather than panicking.
#[cfg(any(test, feature = "egress-oracle"))]
pub(crate) fn enforce(message: &Message, session: &Session, policy: &super::policy::Policy) {
    let found = check(message, session, policy.filter(), policy.state());
    if !found.is_empty() {
        // Straight to the process's stderr: the test harness captures
        // `eprintln!`, and the abort would lose what it captured.
        use std::io::Write;
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "EGRESS ORACLE VIOLATION for session {}", session.id);
        for line in &found {
            let _ = writeln!(err, "  {line}");
        }
        let _ = err.flush();
        std::process::abort();
    }
}
