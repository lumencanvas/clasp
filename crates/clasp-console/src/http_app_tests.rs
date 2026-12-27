//! App rules through the real routes, with a host that keeps its app
//! config in memory.

use std::sync::{Arc, Mutex};

use super::*;
use crate::app_host::{AppView, CheckVerdict, HostAppConfig, TriedWrite};

#[derive(Default)]
struct App {
    saved: Mutex<Option<String>>,
    asked: Mutex<Option<(Option<String>, String, Json)>>,
}

impl HostAppConfig for App {
    fn view(&self) -> AppView {
        AppView {
            file: Some("/srv/app.json".into()),
            in_force: Some(json!({"scopes": ["write:/app/{userId}/**"], "write_rules": []})),
            file_changed: self.saved.lock().unwrap().is_some(),
            file_problem: None,
            warnings: vec!["a warning".into()],
        }
    }

    fn try_write(&self, subject: Option<&str>, address: &str, value: Json) -> TriedWrite {
        *self.asked.lock().unwrap() = Some((subject.map(String::from), address.into(), value));
        TriedWrite {
            rule: Some(0),
            checks: vec![CheckVerdict {
                passed: false,
                detail: Some("field 'owner' at '/app/x' does not match".into()),
            }],
            told: Some("Not allowed by the app's write rules".into()),
            ..Default::default()
        }
    }

    fn check(&self, text: &str) -> Result<Vec<String>, String> {
        serde_json::from_str::<Json>(text)
            .map(|_| Vec::new())
            .map_err(|e| e.to_string())
    }

    fn save(&self, text: &str) -> Result<(), String> {
        *self.saved.lock().unwrap() = Some(text.into());
        Ok(())
    }
}

fn app_rig(tag: &str) -> (Rig, Arc<App>) {
    let rig = rig(tag);
    let app = Arc::new(App::default());
    rig.console.use_app_config(app.clone());
    (rig, app)
}

async fn person(rig: &Rig, admin: &str, role: &str, extra: Json) -> String {
    let mut body = json!({"name": role, "role": role, "password": OTHER});
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    let added = rig
        .call("POST", "/api/people", Some(admin), Some(body))
        .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let who = rig.login(role, OTHER).await;
    rig.call(
        "POST",
        "/api/password",
        Some(&who),
        Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
    )
    .await;
    who
}

#[tokio::test]
async fn without_a_host_the_page_says_so() {
    let rig = rig("app-none");
    let admin = rig.admin().await;
    let view = rig.call("GET", "/api/app", Some(&admin), None).await;
    assert_eq!(view.status, StatusCode::OK);
    assert_eq!(view.body["available"], false);
    let tried = rig
        .call(
            "POST",
            "/api/app/try",
            Some(&admin),
            Some(json!({"user": "ann", "address": "/a", "value": 1})),
        )
        .await;
    assert_eq!(tried.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn anyone_sees_the_rules_and_tries_a_write() {
    let (rig, app) = app_rig("app-try");
    let admin = rig.admin().await;
    let viewer = person(&rig, &admin, "viewer", json!({})).await;
    let view = rig.call("GET", "/api/app", Some(&viewer), None).await;
    assert_eq!(view.body["available"], true);
    assert_eq!(view.body["file"], "/srv/app.json");
    assert_eq!(view.body["in_force"]["scopes"][0], "write:/app/{userId}/**");

    let tried = rig
        .call(
            "POST",
            "/api/app/try",
            Some(&viewer),
            Some(json!({"user": " ann ", "address": "/app/x", "value": {"owner": "bob"}})),
        )
        .await;
    assert_eq!(tried.status, StatusCode::OK, "{}", tried.body);
    assert_eq!(tried.body["passed"], false);
    assert_eq!(tried.body["checks"][0]["passed"], false);
    let asked = app.asked.lock().unwrap().clone().unwrap();
    assert_eq!(
        asked,
        (Some("ann".into()), "/app/x".into(), json!({"owner": "bob"}))
    );

    let nameless = rig
        .call(
            "POST",
            "/api/app/try",
            Some(&viewer),
            Some(json!({"user": "", "address": "/app/x", "value": 1})),
        )
        .await;
    assert_eq!(nameless.status, StatusCode::OK);
    assert_eq!(app.asked.lock().unwrap().clone().unwrap().0, None);
    let bad = rig
        .call(
            "POST",
            "/api/app/try",
            Some(&viewer),
            Some(json!({"user": "ann", "address": "app", "value": 1})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_developer_tries_writes_only_where_they_work() {
    let (rig, _) = app_rig("app-dev");
    let admin = rig.admin().await;
    let dev = person(&rig, &admin, "developer", json!({"namespaces": ["/app"]})).await;
    let at = |address: &str| json!({"user": "ann", "address": address, "value": 1});
    let inside = rig
        .call("POST", "/api/app/try", Some(&dev), Some(at("/app/x")))
        .await;
    assert_eq!(inside.status, StatusCode::OK);
    let outside = rig
        .call("POST", "/api/app/try", Some(&dev), Some(at("/chat/x")))
        .await;
    assert_eq!(outside.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn only_an_admin_checks_and_saves_and_saving_is_audited() {
    let (rig, app) = app_rig("app-save");
    let admin = rig.admin().await;
    let operator = person(&rig, &admin, "operator", json!({})).await;
    let text =
        r#"{"scopes": ["read:/app/**"], "write_rules": [{"path": "/app/{u}", "checks": []}]}"#;
    for path in ["/api/app/check", "/api/app"] {
        let refused = rig
            .call("POST", path, Some(&operator), Some(json!({"text": text})))
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
    }
    let bad = rig
        .call(
            "POST",
            "/api/app/check",
            Some(&admin),
            Some(json!({"text": "{nope"})),
        )
        .await;
    assert_eq!(bad.body["ok"], false);
    assert!(bad.body["problem"].is_string());
    let refused = rig
        .call(
            "POST",
            "/api/app",
            Some(&admin),
            Some(json!({"text": "{nope"})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(app.saved.lock().unwrap().is_none());

    let saved = rig
        .call(
            "POST",
            "/api/app",
            Some(&admin),
            Some(json!({"text": text})),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(saved.body["restart_needed"], true);
    assert_eq!(app.saved.lock().unwrap().as_deref(), Some(text));
    let audit = rig
        .call(
            "GET",
            "/api/audit?action=change-app-config",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(audit.body["matching"], 1);
    let detail = audit.body["entries"][0]["detail"].as_str().unwrap();
    assert!(detail.starts_with("1 scopes, 1 write rules"), "{detail}");
}
