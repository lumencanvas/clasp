//! The HTTP surface end to end, through the real routes.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value as Json};
use tower::ServiceExt;

use crate::{Console, ConsoleConfig, HostInfo, Role};

const GOOD: &str = "violet ferry lamp orbit";
const OTHER: &str = "copper meadow rain signal";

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
    let dir = std::env::temp_dir().join(format!("clasp-console-http-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let router = clasp_router::Router::new(clasp_router::RouterConfig::default());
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
