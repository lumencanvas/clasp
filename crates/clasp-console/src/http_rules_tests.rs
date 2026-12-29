//! Automations through the real routes: live changes and the rules file.

use super::*;

fn rules_rig(tag: &str) -> (Rig, std::path::PathBuf) {
    let router = clasp_router::Router::new(clasp_router::RouterConfig::default())
        .with_rules(clasp_rules::RulesEngine::new());
    let rig = rig_with(tag, router);
    let file = rig.dir.join("rules.json");
    std::fs::write(&file, "{\"rules\": []}\n").unwrap();
    rig.console.use_rules_file(&file);
    (rig, file)
}

#[tokio::test]
async fn a_rule_added_here_is_live_and_kept_in_the_file() {
    let (rig, file) = rules_rig("rules-add");
    let admin = rig.admin().await;
    let rule = json!({
        "id": "fader",
        "trigger": {"type": "on_change", "pattern": "/osc/fader/*"},
        "actions": [{"type": "set_from_trigger", "address": "/lights/master",
                     "transform": {"type": "scale", "factor": 255.0, "offset": 0.0}}]
    });
    let added = rig
        .call("POST", "/api/rules", Some(&admin), Some(rule))
        .await;
    assert_eq!(added.status, StatusCode::CREATED, "{:?}", added.body);

    let listed = rig.call("GET", "/api/rules", Some(&admin), None).await;
    assert_eq!(listed.body["available"], true);
    assert_eq!(listed.body["rules"][0]["id"], "fader");
    let kept = clasp_rules::parse_rules_file(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(kept.len(), 1);

    let off = rig
        .call(
            "POST",
            "/api/rules/fader/enabled",
            Some(&admin),
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT);
    let kept = clasp_rules::parse_rules_file(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(!kept[0].enabled);

    let gone = rig
        .call("DELETE", "/api/rules/fader", Some(&admin), None)
        .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert!(
        clasp_rules::parse_rules_file(&std::fs::read_to_string(&file).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_bad_rule_is_refused_and_a_rule_watching_another_is_noted() {
    let (rig, _) = rules_rig("rules-bad");
    let admin = rig.admin().await;
    let bad =
        json!({"id": "x", "trigger": {"type": "on_change", "pattern": "/a/**"}, "actions": []});
    let refused = rig
        .call("POST", "/api/rules", Some(&admin), Some(bad))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let writer = json!({
        "id": "writer",
        "trigger": {"type": "on_change", "pattern": "/in/x"},
        "actions": [{"type": "set", "address": "/a/b", "value": 1}]
    });
    let watcher = json!({
        "id": "watcher",
        "trigger": {"type": "on_change", "pattern": "/a/**"},
        "actions": [{"type": "set", "address": "/a/c", "value": 2}]
    });
    for rule in [writer, watcher] {
        let added = rig
            .call("POST", "/api/rules", Some(&admin), Some(rule))
            .await;
        assert_eq!(added.status, StatusCode::CREATED);
    }
    let listed = rig.call("GET", "/api/rules", Some(&admin), None).await;
    let notes = |id: &str| {
        listed.body["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()["notes"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(notes("watcher"), 1, "writer writes what watcher watches");
    assert_eq!(notes("writer"), 0, "nothing writes what writer watches");
}

#[tokio::test]
async fn a_developer_changes_only_rules_inside_their_namespaces() {
    let (rig, _) = rules_rig("rules-dev");
    let admin = rig.admin().await;
    rig.call(
        "POST",
        "/api/people",
        Some(&admin),
        Some(json!({"name": "dev", "role": "developer", "password": OTHER, "namespaces": ["/myapp"]})),
    )
    .await;
    let dev = rig.login("dev", OTHER).await;
    rig.call(
        "POST",
        "/api/password",
        Some(&dev),
        Some(json!({"current": OTHER, "new": "amber canyon wool drift"})),
    )
    .await;
    let rule = |id: &str, pattern: &str, address: &str| {
        json!({"id": id, "trigger": {"type": "on_change", "pattern": pattern},
               "actions": [{"type": "set", "address": address, "value": 1}]})
    };
    let theirs = rig
        .call(
            "POST",
            "/api/rules",
            Some(&admin),
            Some(rule("house", "/lights/*", "/lights/all")),
        )
        .await;
    assert_eq!(theirs.status, StatusCode::CREATED);
    let mine = rig
        .call(
            "POST",
            "/api/rules",
            Some(&dev),
            Some(rule("mine", "/myapp/in/*", "/myapp/out")),
        )
        .await;
    assert_eq!(mine.status, StatusCode::CREATED, "{}", mine.body);
    for bad in [
        rule("reach", "/myapp/in/*", "/lights/all"),
        rule("watch", "/**", "/myapp/out"),
        rule("house", "/myapp/in/*", "/myapp/out"),
    ] {
        let reply = rig
            .call("POST", "/api/rules", Some(&dev), Some(bad.clone()))
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{bad}");
    }
    let listed = rig.call("GET", "/api/rules", Some(&dev), None).await;
    let ids: Vec<&str> = listed.body["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["mine"]);
    for (method, path, body) in [
        (
            "POST",
            "/api/rules/house/enabled",
            Some(json!({"enabled": false})),
        ),
        ("DELETE", "/api/rules/house", None),
    ] {
        let reply = rig.call(method, path, Some(&dev), body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    let off = rig
        .call(
            "POST",
            "/api/rules/mine/enabled",
            Some(&dev),
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT);
}
