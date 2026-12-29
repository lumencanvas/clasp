//! The audit log's filters and export through the real routes.

use super::*;

/// The export's text: the rig reads bodies as JSON.
async fn text(rig: &Rig, path: &str, cookie: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let request = Request::builder()
        .uri(path)
        .header(header::HOST, "127.0.0.1:7380")
        .header("x-clasp-console", "1")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    let response = rig.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn the_audit_log_filters_and_saves_as_json_lines() {
    let rig = rig("audit-filter");
    let admin = rig.admin().await;
    for (address, value) in [("/lights/1", 1), ("/lights/2", 2), ("/sound/gain", 3)] {
        let set = rig
            .call(
                "POST",
                "/api/params",
                Some(&admin),
                Some(json!({"address": address, "value": value})),
            )
            .await;
        assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    }

    let all = rig.call("GET", "/api/audit", Some(&admin), None).await;
    assert_eq!(all.status, StatusCode::OK);
    let total = all.body["total"].as_u64().unwrap();
    assert!(total >= 4, "{}", all.body);
    assert!(all.body["actions"]
        .as_array()
        .unwrap()
        .contains(&json!("set")));
    assert_eq!(all.body["actors"], json!(["admin"]));
    assert_eq!(all.body["intact"], true);

    let sets = rig
        .call(
            "GET",
            "/api/audit?action=set&actor=admin&limit=2",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(sets.body["matching"], 3);
    assert_eq!(sets.body["entries"].as_array().unwrap().len(), 2);
    assert_eq!(sets.body["entries"][0]["target"], "/sound/gain");

    let lights = rig
        .call("GET", "/api/audit?find=LIGHTS", Some(&admin), None)
        .await;
    assert_eq!(lights.body["matching"], 2);
    let later = rig
        .call("GET", "/api/audit?since=99999999999", Some(&admin), None)
        .await;
    assert_eq!(later.body["matching"], 0);
    let long = format!("/api/audit?find={}", "x".repeat(201));
    assert_eq!(
        rig.call("GET", &long, Some(&admin), None).await.status,
        StatusCode::BAD_REQUEST
    );

    let (status, headers, body) = text(&rig, "/api/audit/export?action=set", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/x-ndjson");
    assert!(headers[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .contains("clasp-audit-"));
    let lines: Vec<Json> = body
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["target"], "/lights/1", "oldest first");
    assert!(lines[0]["hash"].is_string());

    let after = rig
        .call("GET", "/api/audit?action=export-audit", Some(&admin), None)
        .await;
    assert_eq!(after.body["entries"][0]["target"], "3 entries");
    assert_eq!(after.body["entries"][0]["detail"], "set");
}
