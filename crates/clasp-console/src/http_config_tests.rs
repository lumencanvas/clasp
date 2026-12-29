//! Settings through the real routes, with a host that only records what
//! it was asked: who may change them, what is checked, what is audited,
//! and the sign-ins kept for a restart.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::{Change, Changes, Checked, HostConfig, Outcome};

#[derive(Default)]
struct Recorder {
    applied: Mutex<Vec<(Changes, String, Option<Duration>)>>,
}

impl HostConfig for Recorder {
    fn view(&self) -> Json {
        json!({"started_at": 1, "settings": []})
    }

    fn check(&self, changes: &Changes) -> Checked {
        let mut checked = Checked::default();
        if changes.contains_key("--bad") {
            checked.errors.push("--bad: no such setting".into());
        }
        if changes.contains_key("--console-bind") {
            checked.risky.push("--console-bind".into());
        }
        if changes.contains_key("--nats-password") {
            checked.secret.push("--nats-password".into());
        }
        checked
    }

    fn apply(
        &self,
        changes: &Changes,
        by: &str,
        keep: Option<Duration>,
    ) -> Result<Outcome, String> {
        self.applied
            .lock()
            .unwrap()
            .push((changes.clone(), by.to_string(), keep));
        Ok(Outcome {
            restarting: true,
            note: None,
        })
    }

    fn keep(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn undo(&self, _: &str) -> Result<Outcome, String> {
        Err("Nothing is being tried.".into())
    }

    fn restart(&self, _: &str) -> Result<Outcome, String> {
        Ok(Outcome {
            restarting: true,
            note: None,
        })
    }
}

fn set(flag: &str, value: Json) -> Json {
    json!({ "changes": { flag: { "set": value } } })
}

#[tokio::test]
async fn without_a_host_settings_are_shown_only() {
    let rig = rig("config-none");
    let admin = rig.admin().await;
    let view = rig.call("GET", "/api/config", Some(&admin), None).await;
    assert_eq!(view.status, StatusCode::OK);
    assert_eq!(view.body["editable"], false);
    let check = rig
        .call(
            "POST",
            "/api/config/check",
            Some(&admin),
            Some(set("--name", json!("x"))),
        )
        .await;
    assert_eq!(check.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_an_admin_changes_settings_and_a_bad_change_is_refused() {
    let rig = rig("config-roles");
    let host = Arc::new(Recorder::default());
    rig.console.use_config(host.clone());
    let admin = rig.admin().await;
    let reply = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "otto", "role": "operator", "password": OTHER})),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let otto = rig.login("otto", OTHER).await;
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&otto),
            Some(json!({"current": OTHER, "new": "quiet harbor lantern moss"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);

    let seen = rig.call("GET", "/api/config", Some(&otto), None).await;
    assert_eq!(seen.body["editable"], true, "an operator sees the settings");
    for path in ["/api/config/check", "/api/config/apply"] {
        let refused = rig
            .call("POST", path, Some(&otto), Some(set("--name", json!("x"))))
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
    }
    let restart = rig.call("POST", "/api/restart", Some(&otto), None).await;
    assert_eq!(restart.status, StatusCode::FORBIDDEN);

    let bad = rig
        .call(
            "POST",
            "/api/config/apply",
            Some(&admin),
            Some(set("--bad", json!(1))),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        host.applied.lock().unwrap().is_empty(),
        "nothing was applied"
    );
}

#[tokio::test]
async fn a_change_is_applied_audited_without_secrets_and_sign_ins_are_kept() {
    let rig = rig("config-apply");
    let host = Arc::new(Recorder::default());
    rig.console.use_config(host.clone());
    let admin = rig.admin().await;

    let plain = rig
        .call(
            "POST",
            "/api/config/apply",
            Some(&admin),
            Some(set("--name", json!("Stage"))),
        )
        .await;
    assert_eq!(plain.status, StatusCode::ACCEPTED, "{:?}", plain.body);
    assert_eq!(plain.body["restarting"], true);
    assert_eq!(plain.body["keep_within"], Json::Null, "nothing risky");
    assert!(
        rig.dir.join(super::super::CARRY).exists(),
        "sign-ins are kept for the restart"
    );

    let risky = rig
        .call(
            "POST",
            "/api/config/apply",
            Some(&admin),
            Some(set("--console-bind", json!("0.0.0.0:7380"))),
        )
        .await;
    assert_eq!(
        risky.body["keep_within"], 120,
        "a risky change must be kept"
    );

    let secret = rig
        .call(
            "POST",
            "/api/config/apply",
            Some(&admin),
            Some(json!({ "changes": {
                "--nats-password": { "set": "hunter2-secret" },
                "--name": "reset"
            }})),
        )
        .await;
    assert_eq!(secret.status, StatusCode::ACCEPTED);
    {
        let applied = host.applied.lock().unwrap();
        assert_eq!(applied.len(), 3);
        assert_eq!(applied[1].2, Some(Duration::from_secs(120)));
        assert_eq!(applied[2].0.get("--name"), Some(&Change::Reset));
        assert_eq!(applied[2].1, "admin");
    }

    let audit = rig.call("GET", "/api/audit", Some(&admin), None).await;
    let text = audit.body.to_string();
    assert!(text.contains("change-settings"));
    assert!(text.contains("--nats-password (secret)"), "{text}");
    assert!(
        !text.contains("hunter2-secret"),
        "a secret never reaches the log"
    );
}
