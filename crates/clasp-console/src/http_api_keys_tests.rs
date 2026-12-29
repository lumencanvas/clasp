//! Console keys for scripts through the real routes.

use super::*;

/// A call as a script makes it: the key as a bearer token, and neither the
/// console's header nor a cookie.
async fn scripted(rig: &Rig, method: &str, path: &str, key: &str, body: Option<Json>) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:7380")
        .header(header::AUTHORIZATION, format!("Bearer {key}"));
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    rig.send(request).await
}

async fn mint(rig: &Rig, admin: &str, label: &str, role: &str) -> (String, String) {
    let made = rig
        .call(
            "POST",
            "/api/api-keys",
            Some(admin),
            Some(json!({"label": label, "role": role, "days": 30})),
        )
        .await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.body);
    (
        made.body["token"].as_str().unwrap().to_string(),
        made.body["key"]["id"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn a_script_acts_with_its_keys_role_until_revoked() {
    let rig = rig("api-keys");
    let admin = rig.admin().await;
    let (reader, _) = mint(&rig, &admin, "dashboard", "viewer").await;
    let (writer, writer_id) = mint(&rig, &admin, "show control", "operator").await;
    assert!(reader.starts_with("clasp_ck_"));

    let seen = scripted(&rig, "GET", "/api/overview", &reader, None).await;
    assert_eq!(seen.status, StatusCode::OK, "{}", seen.body);
    let set = json!({"address": "/show/scene", "value": 2});
    let refused = scripted(&rig, "POST", "/api/params", &reader, Some(set.clone())).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let written = scripted(&rig, "POST", "/api/params", &writer, Some(set)).await;
    assert_eq!(written.status, StatusCode::OK, "{}", written.body);

    let audit = rig
        .call("GET", "/api/audit?action=set", Some(&admin), None)
        .await;
    assert_eq!(
        audit.body["entries"][0]["actor"],
        format!("show control (key {writer_id})")
    );

    // People and keys are for people.
    let (root, _) = mint(&rig, &admin, "automation", "admin").await;
    for (method, path, body) in [
        ("GET", "/api/api-keys", None),
        (
            "POST",
            "/api/api-keys",
            Some(json!({"label": "more", "role": "admin"})),
        ),
        (
            "POST",
            "/api/people",
            Some(json!({"name": "eve", "role": "admin", "password": GOOD})),
        ),
    ] {
        let reply = scripted(&rig, method, path, &root, body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    let audit_read = scripted(&rig, "GET", "/api/audit", &root, None).await;
    assert_eq!(audit_read.status, StatusCode::OK);

    let listed = rig.call("GET", "/api/api-keys", Some(&admin), None).await;
    let keys = listed.body.as_array().unwrap();
    assert_eq!(keys.len(), 3);
    assert!(keys
        .iter()
        .all(|k| k.get("digest").is_some() && k.get("token").is_none()));
    let used = keys.iter().find(|k| k["id"] == writer_id.as_str()).unwrap();
    assert_eq!(used["role"], "operator");

    let gone = rig
        .call(
            "DELETE",
            &format!("/api/api-keys/{writer_id}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(gone.status, StatusCode::OK);
    let after = scripted(&rig, "GET", "/api/overview", &writer, None).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    let unknown = scripted(&rig, "GET", "/api/overview", "clasp_ck_unknown", None).await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_key_needs_a_role_and_a_sensible_life() {
    let rig = rig("api-keys-bad");
    let admin = rig.admin().await;
    for body in [
        json!({"label": "x", "role": "owner", "days": 30}),
        json!({"label": "x", "role": "developer", "days": 30}),
        json!({"label": "x", "role": "viewer", "days": 0}),
        json!({"label": "x", "role": "viewer", "days": 99999}),
        json!({"label": "", "role": "viewer"}),
    ] {
        let reply = rig
            .call("POST", "/api/api-keys", Some(&admin), Some(body.clone()))
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
    }
    let forever = rig
        .call(
            "POST",
            "/api/api-keys",
            Some(&admin),
            Some(json!({"label": "x", "role": "viewer"})),
        )
        .await;
    assert_eq!(forever.status, StatusCode::OK);
    assert!(forever.body["key"].get("expires_at").is_none());
}

#[tokio::test]
async fn removing_a_person_revokes_the_keys_they_made() {
    let rig = rig("api-keys-owner");
    let admin = rig.admin().await;
    let added = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "otto", "role": "admin", "password": OTHER})),
        )
        .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let otto = rig.login("otto", OTHER).await;
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&otto),
            Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);
    let (ottos, _) = mint(&rig, &otto, "otto's script", "admin").await;
    let (mine, _) = mint(&rig, &admin, "my script", "viewer").await;
    assert_eq!(
        scripted(&rig, "GET", "/api/overview", &ottos, None)
            .await
            .status,
        StatusCode::OK
    );

    let removed = rig
        .call("DELETE", "/api/people/otto", Some(&admin), None)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(
        scripted(&rig, "GET", "/api/overview", &ottos, None)
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        scripted(&rig, "GET", "/api/overview", &mine, None)
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn keys_follow_their_maker_through_a_rename_and_go_when_they_are_demoted() {
    let rig = rig("api-keys-demoted");
    let admin = rig.admin().await;
    let added = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "otto", "role": "admin", "password": OTHER})),
        )
        .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let otto = rig.login("otto", OTHER).await;
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&otto),
            Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);
    let (ottos, _) = mint(&rig, &otto, "otto's script", "admin").await;
    let overview = |key: String| {
        let rig = &rig;
        async move {
            scripted(rig, "GET", "/api/overview", &key, None)
                .await
                .status
        }
    };

    let renamed = rig
        .call(
            "PATCH",
            "/api/people/otto",
            Some(&admin),
            Some(json!({"rename": "otto2"})),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::NO_CONTENT, "{}", renamed.body);
    assert_eq!(overview(ottos.clone()).await, StatusCode::OK);
    let keys = rig.call("GET", "/api/api-keys", Some(&admin), None).await;
    assert_eq!(keys.body[0]["created_by"], "otto2", "{}", keys.body);

    let demoted = rig
        .call(
            "PATCH",
            "/api/people/otto2",
            Some(&admin),
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(demoted.status, StatusCode::NO_CONTENT, "{}", demoted.body);
    assert_eq!(overview(ottos).await, StatusCode::UNAUTHORIZED);
}
