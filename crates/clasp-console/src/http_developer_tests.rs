//! The developer role through the real routes: inside their namespaces
//! only.

use super::*;

/// Add a developer in `namespaces` and sign them in with a password of
/// their own.
async fn developer(rig: &Rig, admin: &str, namespaces: Json) -> String {
    let added = rig
        .call(
            "POST",
            "/api/people",
            Some(admin),
            Some(json!({"name": "dev", "role": "developer", "password": OTHER, "namespaces": namespaces})),
        )
        .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let dev = rig.login("dev", OTHER).await;
    let changed = rig
        .call(
            "POST",
            "/api/password",
            Some(&dev),
            Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
        )
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);
    dev
}

async fn mint(rig: &Rig, who: &str, scopes: Json) -> Reply {
    rig.call(
        "POST",
        "/api/keys",
        Some(who),
        Some(json!({"label": "k", "scopes": scopes})),
    )
    .await
}

async fn person(rig: &Rig, admin: &str) -> Json {
    let people = rig.call("GET", "/api/people", Some(admin), None).await;
    people
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "dev")
        .cloned()
        .unwrap()
}

async fn set(rig: &Rig, who: &str, address: &str) -> StatusCode {
    rig.call(
        "POST",
        "/api/params",
        Some(who),
        Some(json!({"address": address, "value": 1})),
    )
    .await
    .status
}

#[tokio::test]
async fn a_developer_sees_and_changes_values_only_in_their_namespaces() {
    let rig = rig("dev-values");
    let admin = rig.admin().await;
    let dev = developer(&rig, &admin, json!(["/myapp/**"])).await;
    let me = rig.call("GET", "/api/state", Some(&dev), None).await;
    assert_eq!(me.body["me"]["role"], "developer");
    assert_eq!(me.body["me"]["namespaces"], json!(["/myapp"]));

    assert_eq!(set(&rig, &admin, "/other/x").await, StatusCode::OK);
    assert_eq!(set(&rig, &dev, "/myapp/x").await, StatusCode::OK);
    assert_eq!(set(&rig, &dev, "/other/x").await, StatusCode::FORBIDDEN);
    assert_eq!(set(&rig, &dev, "/myapp2/x").await, StatusCode::FORBIDDEN);

    let mine = rig.call("GET", "/api/params", Some(&dev), None).await;
    let addresses: Vec<&str> = mine.body["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["address"].as_str().unwrap())
        .collect();
    assert_eq!(addresses, ["/myapp/x"]);
    assert_eq!(mine.body["total"], 1);
    let all = rig.call("GET", "/api/params", Some(&admin), None).await;
    assert_eq!(all.body["total"], 2);
    let outside = rig
        .call("GET", "/api/params?pattern=/other/**", Some(&dev), None)
        .await;
    assert_eq!(outside.status, StatusCode::FORBIDDEN);
    assert!(outside.body["error"].as_str().unwrap().contains("/myapp"));

    for path in [
        "/api/params/who?address=/other/x",
        "/api/history/search?pattern=/**/x",
    ] {
        let reply = rig.call("GET", path, Some(&dev), None).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
    }
    let publish = rig
        .call(
            "POST",
            "/api/publish",
            Some(&dev),
            Some(json!({"address": "/other/go", "value": 1})),
        )
        .await;
    assert_eq!(publish.status, StatusCode::FORBIDDEN);

    // Running the relay is not theirs.
    for (method, path) in [
        ("POST", "/api/sessions/x/disconnect"),
        ("GET", "/api/changes"),
        ("GET", "/api/people"),
    ] {
        let reply = rig.call(method, path, Some(&dev), Some(json!({}))).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
}

#[tokio::test]
async fn a_developer_makes_keys_inside_and_revokes_only_their_own() {
    let rig = rig("dev-keys");
    let keys = std::sync::Arc::new(crate::keys::Keys::open(&rig.dir.join("keys")).unwrap());
    rig.console.use_keys(keys);
    let admin = rig.admin().await;
    let dev = developer(&rig, &admin, json!(["/myapp", "/shared/lights"])).await;
    let theirs = mint(&rig, &admin, json!(["read:/**"])).await;
    assert_eq!(theirs.status, StatusCode::CREATED);
    let made = mint(
        &rig,
        &dev,
        json!(["write:/myapp/**", "read:/shared/lights/*"]),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    for scopes in [
        json!(["read:/**"]),
        json!(["admin:/myapp/**"]),
        json!(["write:/myapp/**", "write:/x/**"]),
    ] {
        assert_eq!(
            mint(&rig, &dev, scopes.clone()).await.status,
            StatusCode::FORBIDDEN,
            "{scopes}"
        );
    }

    let listed = rig.call("GET", "/api/keys", Some(&dev), None).await;
    let ids: Vec<&str> = listed.body["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [made.body["key"]["id"].as_str().unwrap()]);
    let admins = theirs.body["key"]["id"].as_str().unwrap();
    let revoke = rig
        .call(
            "POST",
            &format!("/api/keys/{admins}/revoke"),
            Some(&dev),
            Some(json!({})),
        )
        .await;
    assert_eq!(revoke.status, StatusCode::FORBIDDEN);
    let own = made.body["key"]["id"].as_str().unwrap();
    let revoked = rig
        .call(
            "POST",
            &format!("/api/keys/{own}/revoke"),
            Some(&dev),
            Some(json!({})),
        )
        .await;
    assert_eq!(revoked.status, StatusCode::OK);
}

#[tokio::test]
async fn a_developer_needs_a_namespace_and_loses_it_with_the_role() {
    let rig = rig("dev-people");
    let admin = rig.admin().await;
    let none = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "dev", "role": "developer", "password": OTHER})),
        )
        .await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let wild = rig
        .call(
            "POST",
            "/api/people",
            Some(&admin),
            Some(json!({"name": "dev", "role": "developer", "password": OTHER, "namespaces": ["/a/*/b"]})),
        )
        .await;
    assert_eq!(wild.status, StatusCode::BAD_REQUEST);
    developer(&rig, &admin, json!(["/myapp"])).await;

    let moved = rig
        .call(
            "PATCH",
            "/api/people/dev",
            Some(&admin),
            Some(json!({"namespaces": ["/other"]})),
        )
        .await;
    assert_eq!(moved.status, StatusCode::NO_CONTENT);
    assert_eq!(person(&rig, &admin).await["namespaces"], json!(["/other"]));
    let promoted = rig
        .call(
            "PATCH",
            "/api/people/dev",
            Some(&admin),
            Some(json!({"role": "operator"})),
        )
        .await;
    assert_eq!(promoted.status, StatusCode::NO_CONTENT);
    assert_eq!(person(&rig, &admin).await["namespaces"], json!([]));
    let back = rig
        .call(
            "PATCH",
            "/api/people/dev",
            Some(&admin),
            Some(json!({"role": "developer"})),
        )
        .await;
    assert_eq!(
        back.status,
        StatusCode::BAD_REQUEST,
        "a developer needs namespaces again"
    );
    let audit = rig
        .call(
            "GET",
            "/api/audit?action=set-namespaces",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(audit.body["matching"], 2);
}
