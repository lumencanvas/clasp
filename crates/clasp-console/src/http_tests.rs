//! The HTTP surface end to end, through the real routes.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value as Json};
use tower::ServiceExt;

use crate::{Console, ConsoleConfig, HostInfo, Role};

const GOOD: &str = "violet ferry lamp orbit";
const OTHER: &str = "copper meadow rain signal";

#[cfg(feature = "rules")]
#[path = "http_rules_tests.rs"]
mod rules;

#[path = "http_config_tests.rs"]
mod config;

#[path = "http_bridges_tests.rs"]
mod bridges;

#[path = "http_history_tests.rs"]
mod history;

#[path = "http_cluster_tests.rs"]
mod cluster;

#[path = "http_diagnostics_tests.rs"]
mod diagnostics;

#[path = "http_audit_tests.rs"]
mod audit;

#[path = "http_api_keys_tests.rs"]
mod api_keys;

#[path = "http_developer_tests.rs"]
mod developer;

#[path = "http_app_tests.rs"]
mod app;

struct Rig {
    console: Console,
    app: axum::Router,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(tag: &str) -> Rig {
    rig_with(
        tag,
        clasp_router::Router::new(clasp_router::RouterConfig::default()),
    )
}

fn rig_with(tag: &str, router: clasp_router::Router) -> Rig {
    let dir = std::env::temp_dir().join(format!("clasp-console-http-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = HostInfo {
        product: "clasp-test".into(),
        version: "1".into(),
        ..Default::default()
    };
    let console = Console::new(ConsoleConfig::new(&dir), router.admin(), host).unwrap();
    // The router must outlive the requests: keep it alive with the console.
    std::mem::forget(router);
    let app = console.routes();
    Rig { console, app, dir }
}

struct Reply {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Json,
}

impl Rig {
    async fn call(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: Option<Json>,
    ) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:7380")
            .header("x-clasp-console", "1");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let request = match body {
            Some(body) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        }
        .unwrap();
        self.send(request).await
    }

    async fn send(&self, request: Request<Body>) -> Reply {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or(Json::Null);
        Reply {
            status,
            headers,
            body,
        }
    }

    fn setup_token(&self) -> String {
        let link = self.console.setup_link().expect("setup is pending");
        link.split('#').nth(1).unwrap().to_string()
    }

    /// Set up the admin and return their cookie.
    async fn admin(&self) -> String {
        let token = self.setup_token();
        let reply = self
            .call(
                "POST",
                "/api/setup",
                None,
                Some(json!({"token": token, "name": "admin", "password": GOOD})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{:?}", reply.body);
        cookie_of(&reply)
    }

    async fn login(&self, name: &str, password: &str) -> String {
        let reply = self
            .call(
                "POST",
                "/api/login",
                None,
                Some(json!({"name": name, "password": password})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{:?}", reply.body);
        cookie_of(&reply)
    }
}

fn cookie_of(reply: &Reply) -> String {
    let set = reply
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Strict"),
        "{set}"
    );
    set.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn setup_then_sign_in_then_see_the_router() {
    let rig = rig("flow");
    let state = rig.call("GET", "/api/state", None, None).await;
    assert_eq!(state.body["setup"], true);
    assert_eq!(state.body["me"], Json::Null);
    assert_eq!(
        rig.call("GET", "/api/overview", None, None).await.status,
        StatusCode::UNAUTHORIZED
    );

    let wrong = rig
        .call(
            "POST",
            "/api/setup",
            None,
            Some(json!({"token": "nope", "name": "admin", "password": GOOD})),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let cookie = rig.admin().await;
    let state = rig.call("GET", "/api/state", Some(&cookie), None).await;
    assert_eq!(state.body["setup"], false);
    assert_eq!(state.body["me"]["role"], "admin");

    let overview = rig.call("GET", "/api/overview", Some(&cookie), None).await;
    assert_eq!(overview.status, StatusCode::OK);
    assert_eq!(overview.body["sessions"], 0);
    assert_eq!(overview.body["product"], "clasp-test");
    assert_eq!(
        overview.headers.get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let out = rig.call("POST", "/api/logout", Some(&cookie), None).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert_eq!(
        rig.call("GET", "/api/overview", Some(&cookie), None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn changes_must_come_from_the_console_itself() {
    let rig = rig("csrf");
    let cookie = rig.admin().await;
    let body = json!({"address": "/a", "value": 1}).to_string();
    let without_header = Request::builder()
        .method("POST")
        .uri("/api/params")
        .header(header::HOST, "127.0.0.1:7380")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(rig.send(without_header).await.status, StatusCode::FORBIDDEN);

    let other_site = Request::builder()
        .method("POST")
        .uri("/api/params")
        .header(header::HOST, "127.0.0.1:7380")
        .header(header::ORIGIN, "http://evil.example")
        .header("x-clasp-console", "1")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.clone()))
        .unwrap();
    assert_eq!(rig.send(other_site).await.status, StatusCode::FORBIDDEN);

    let same_site = Request::builder()
        .method("POST")
        .uri("/api/params")
        .header(header::HOST, "127.0.0.1:7380")
        .header(header::ORIGIN, "http://127.0.0.1:7380")
        .header("x-clasp-console", "1")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap();
    let reply = rig.send(same_site).await;
    assert_eq!(reply.status, StatusCode::OK, "{:?}", reply.body);
    assert!(reply.body["revision"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn unknown_hosts_are_refused_and_pages_carry_security_headers() {
    let rig = rig("host");
    let rebinding = Request::builder()
        .uri("/api/state")
        .header(header::HOST, "attacker.example")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        rig.send(rebinding).await.status,
        StatusCode::MISDIRECTED_REQUEST
    );

    let page = rig.call("GET", "/clients", None, None).await;
    assert_eq!(page.status, StatusCode::OK);
    let csp = page
        .headers
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("frame-ancestors 'none'"));
    assert_eq!(page.headers.get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
    assert_eq!(
        rig.call("GET", "/missing.js", None, None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        rig.call("GET", "/api/nothing", None, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn roles_decide_what_each_person_may_do() {
    let rig = rig("roles");
    let admin = rig.admin().await;
    for (name, role) in [("vera", "viewer"), ("otto", "operator")] {
        let reply = rig
            .call(
                "POST",
                "/api/people",
                Some(&admin),
                Some(json!({"name": name, "role": role, "password": OTHER})),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    }

    let vera = rig.login("vera", OTHER).await;
    let blocked = rig.call("GET", "/api/overview", Some(&vera), None).await;
    assert_eq!(
        blocked.status,
        StatusCode::FORBIDDEN,
        "a first password must be changed"
    );
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&vera),
            Some(json!({"current": OTHER, "new": "quiet harbor lantern moss"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{:?}", changed.body);
    assert_eq!(
        rig.call("GET", "/api/overview", Some(&vera), None)
            .await
            .status,
        StatusCode::OK
    );
    let set = json!({"address": "/a", "value": 1});
    assert_eq!(
        rig.call("POST", "/api/params", Some(&vera), Some(set.clone()))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        rig.call("GET", "/api/people", Some(&vera), None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    let otto = rig.login("otto", OTHER).await;
    rig.call(
        "POST",
        "/api/password",
        Some(&otto),
        Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
    )
    .await;
    assert_eq!(
        rig.call("POST", "/api/params", Some(&otto), Some(set))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        rig.call("GET", "/api/audit", Some(&otto), None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    let audit = rig.call("GET", "/api/audit", Some(&admin), None).await;
    assert_eq!(audit.body["intact"], true);
    let actions: Vec<&str> = audit.body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert!(
        actions.contains(&"set") && actions.contains(&"add-person"),
        "{actions:?}"
    );

    let people = rig.call("GET", "/api/people", Some(&admin), None).await;
    let otto_entry = people
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "otto")
        .unwrap();
    assert_eq!(otto_entry["role"], Role::Operator.as_str());
    assert!(
        !people.body.to_string().contains("argon2"),
        "hashes never leave"
    );
}

#[tokio::test]
async fn params_list_what_the_router_holds() {
    let rig = rig("params");
    let admin = rig.admin().await;
    for (address, value) in [
        ("/stage/dimmer", json!(0.5)),
        ("/stage/name", json!("front")),
    ] {
        rig.call(
            "POST",
            "/api/params",
            Some(&admin),
            Some(json!({"address": address, "value": value})),
        )
        .await;
    }
    let list = rig
        .call(
            "GET",
            "/api/params?pattern=/stage/**&limit=10",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(list.body["total"], 2);
    assert_eq!(list.body["params"][0]["address"], "/stage/dimmer");
    assert_eq!(list.body["params"][0]["value"], 0.5);
    assert_eq!(list.body["params"][0]["writer"], "console:admin");
    let bad = rig
        .call("GET", "/api/params?pattern=", Some(&admin), None)
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_page_is_told_what_the_person_may_do() {
    let rig = rig("actions");
    let before = rig.call("GET", "/api/state", None, None).await;
    assert_eq!(before.body["actions"], json!([]));
    let admin = rig.admin().await;
    let state = rig.call("GET", "/api/state", Some(&admin), None).await;
    let actions = state.body["actions"].as_array().unwrap();
    assert!(actions.contains(&json!("manage_people")));
    assert!(actions.contains(&json!("tap")));
}

#[tokio::test]
async fn the_host_says_where_clients_can_reach_it() {
    let rig = rig("reach");
    let admin = rig.admin().await;
    let host = rig.call("GET", "/api/host", Some(&admin), None).await;
    assert_eq!(host.status, StatusCode::OK);
    assert_eq!(host.body["product"], "clasp-test");
    assert!(host.body["reach"]["addresses"].is_array());
    assert!(host.body["capabilities"].is_array());
}

#[tokio::test]
async fn recent_changes_leave_out_sign_ins_and_viewers() {
    let rig = rig("changes");
    let admin = rig.admin().await;
    let added = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "vera", "role": "viewer", "password": OTHER})),
        )
        .await;
    assert_eq!(added.status, StatusCode::CREATED);
    let changes = rig.call("GET", "/api/changes", Some(&admin), None).await;
    assert_eq!(changes.status, StatusCode::OK);
    let list = changes.body["changes"].as_array().unwrap();
    assert!(list.iter().any(|c| c["action"] == "add-person"));
    assert!(list
        .iter()
        .all(|c| c["action"] != "sign-in" && c.get("ip").is_none()));

    let vera = rig.login("vera", OTHER).await;
    rig.call(
        "POST",
        "/api/password",
        Some(&vera),
        Some(json!({"current": OTHER, "new": "quiet harbor lantern moss"})),
    )
    .await;
    let refused = rig.call("GET", "/api/changes", Some(&vera), None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_overview_takes_a_window_and_counts_transports() {
    let rig = rig("window");
    let admin = rig.admin().await;
    let day = rig
        .call("GET", "/api/overview?window=24h", Some(&admin), None)
        .await;
    assert_eq!(day.status, StatusCode::OK);
    assert!(day.body["history"].is_array());
    assert!(day.body["transports"].is_object());
    assert!(day.body["since"].as_u64().unwrap() > 0);
    let bad = rig
        .call("GET", "/api/overview?window=1y", Some(&admin), None)
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_address_says_who_listens_and_who_may_write() {
    let rig = rig("who");
    let admin = rig.admin().await;
    let who = rig
        .call("GET", "/api/params/who?address=/a/b", Some(&admin), None)
        .await;
    assert_eq!(who.status, StatusCode::OK, "{:?}", who.body);
    assert_eq!(who.body["listeners_total"], 0);
    assert!(who.body["writers"].is_array());
    let bad = rig
        .call(
            "GET",
            "/api/params/who?address=nope%20[",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let patterns = rig.call("GET", "/api/patterns", Some(&admin), None).await;
    assert_eq!(patterns.status, StatusCode::OK);
    assert!(patterns.body["patterns"].is_array());
}

#[tokio::test]
async fn an_operator_publishes_and_sets_only_at_a_revision() {
    let rig = rig("send");
    let admin = rig.admin().await;
    let sent = rig
        .call(
            "POST",
            "/api/publish",
            Some(&admin),
            Some(json!({"address": "/go", "value": 1})),
        )
        .await;
    assert_eq!(sent.status, StatusCode::OK, "{:?}", sent.body);
    assert_eq!(sent.body["reached"], 0);
    let first = rig
        .call(
            "POST",
            "/api/params",
            Some(&admin),
            Some(json!({"address": "/v", "value": 1})),
        )
        .await;
    let revision = first.body["revision"].as_u64().unwrap();
    let stale = json!({"address": "/v", "value": 2, "if_revision": revision + 5});
    let refused = rig
        .call("POST", "/api/params", Some(&admin), Some(stale))
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{:?}", refused.body);
    let pattern = json!({"address": "/v/*", "value": 2});
    let bad = rig
        .call("POST", "/api/params", Some(&admin), Some(pattern))
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let changes = rig.call("GET", "/api/changes", Some(&admin), None).await;
    assert!(changes.body["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["action"] == "publish"));
}

#[tokio::test]
async fn check_as_needs_a_connected_client_and_a_known_action() {
    let rig = rig("check");
    let admin = rig.admin().await;
    let gone = rig
        .call(
            "GET",
            "/api/check?session=nobody&action=read&address=/a",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let odd = rig
        .call(
            "GET",
            "/api/check?session=nobody&action=fly&address=/a",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(odd.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn keys_are_shown_once_and_need_the_host_to_check_them() {
    let rig = rig("keys");
    let admin = rig.admin().await;
    let off = rig.call("GET", "/api/keys", Some(&admin), None).await;
    assert_eq!(off.body["available"], false);
    let refused = rig
        .call(
            "POST",
            "/api/keys",
            Some(&admin),
            Some(json!({"label": "x", "scopes": ["read:/**"]})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    let store = std::sync::Arc::new(crate::Keys::open(&rig.dir).unwrap());
    rig.console.use_keys(std::sync::Arc::clone(&store));
    let made = rig
        .call(
            "POST",
            "/api/keys",
            Some(&admin),
            Some(json!({"label": "Lighting desk", "scopes": ["write:/light/**"], "expires_days": 30})),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    let token = made.body["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("ckey_"));
    let id = made.body["key"]["id"].as_str().unwrap().to_string();
    use clasp_core::security::{TokenValidator, ValidationResult};
    assert!(matches!(store.validate(&token), ValidationResult::Valid(_)));

    let listed = rig.call("GET", "/api/keys", Some(&admin), None).await;
    let text = listed.body.to_string();
    assert!(!text.contains(&token) && !text.contains("digest"));

    let bad = rig
        .call(
            "POST",
            "/api/keys",
            Some(&admin),
            Some(json!({"label": "y", "scopes": ["fly:/**"]})),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    let revoked = rig
        .call(
            "POST",
            &format!("/api/keys/{id}/revoke"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::OK);
    assert_eq!(revoked.body["key"]["live"], false);
    assert!(matches!(
        store.validate(&token),
        ValidationResult::Invalid(_)
    ));
    let gone = rig
        .call("DELETE", &format!("/api/keys/{id}"), Some(&admin), None)
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
}
