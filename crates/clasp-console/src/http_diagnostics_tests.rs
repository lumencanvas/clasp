//! Diagnostics through the real routes.

use std::sync::{Arc, Mutex};

use super::*;
use crate::diagnostics_host::{Check, CheckState, HostDiagnostics, LogLevel, LogLine};
use crate::history_host::Answer;

struct Host {
    level: Mutex<String>,
}

impl HostDiagnostics for Host {
    fn checks(&self) -> Answer<Vec<Check>> {
        Box::pin(async {
            Ok(vec![Check::new(
                "listener-websocket",
                "Ways in",
                "WebSocket answers on 127.0.0.1:7330",
                CheckState::Ok,
                "It took the connection.",
            )])
        })
    }

    fn log_level(&self) -> Option<LogLevel> {
        Some(LogLevel {
            current: self.level.lock().unwrap().clone(),
            started: "info".into(),
        })
    }

    fn set_log_level(&self, filter: &str) -> Result<LogLevel, String> {
        if filter.contains('!') {
            return Err("That is not a filter.".into());
        }
        *self.level.lock().unwrap() = filter.to_string();
        Ok(self.log_level().unwrap())
    }

    fn metrics(&self) -> Option<String> {
        Some("clasp_sessions 2\n".into())
    }

    fn warnings(&self) -> Option<Vec<LogLine>> {
        Some(vec![LogLine {
            at: 1,
            level: "WARN".into(),
            target: "clasp_relay::console".into(),
            message: "Open this link: http://127.0.0.1:7380/setup#s3cr3t".into(),
        }])
    }
}

fn host() -> Arc<Host> {
    Arc::new(Host {
        level: Mutex::new("info".into()),
    })
}

#[tokio::test]
async fn without_a_host_the_console_runs_its_own_checks() {
    let rig = rig("diag-own");
    let admin = rig.admin().await;
    let reply = rig
        .call("GET", "/api/diagnostics/checks", Some(&admin), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let ids: Vec<&str> = reply.body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"behind") && ids.contains(&"sign-in"),
        "{ids:?}"
    );
    assert!(ids.contains(&"console-data-writable"), "{ids:?}");
    let bus = reply.body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "bus")
        .unwrap();
    assert_eq!(bus["state"], "off");

    let body = rig
        .call("GET", "/api/diagnostics", Some(&admin), None)
        .await;
    assert_eq!(body.status, StatusCode::OK, "{}", body.body);
    assert_eq!(body.body["behind"], json!([]));
    assert_eq!(body.body["refused"]["codes"], json!([]));
    assert!(body.body["log"].is_null());
    assert!(body.body["warnings"].is_null());

    let metrics = rig.call("GET", "/api/metrics", Some(&admin), None).await;
    assert_eq!(metrics.status, StatusCode::NOT_FOUND);
    let level = rig
        .call(
            "POST",
            "/api/log-level",
            Some(&admin),
            Some(json!({"filter": "debug"})),
        )
        .await;
    assert_eq!(level.status, StatusCode::NOT_FOUND);
    let read = rig.call("GET", "/api/log-level", Some(&admin), None).await;
    assert_eq!(read.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_host_adds_checks_log_level_metrics_and_warnings() {
    let rig = rig("diag-host");
    rig.console.use_diagnostics(host());
    let admin = rig.admin().await;

    let reply = rig
        .call("GET", "/api/diagnostics/checks", Some(&admin), None)
        .await;
    assert_eq!(reply.body["checks"][0]["id"], "listener-websocket");

    let body = rig
        .call("GET", "/api/diagnostics?window=24h", Some(&admin), None)
        .await;
    assert_eq!(body.body["log"]["current"], "info");
    let warning = body.body["warnings"][0]["message"].as_str().unwrap();
    assert!(warning.ends_with("/setup#(hidden)"), "{warning}");
    let bad = rig
        .call("GET", "/api/diagnostics?window=2d", Some(&admin), None)
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    let metrics = rig.call("GET", "/api/metrics", Some(&admin), None).await;
    assert_eq!(metrics.status, StatusCode::OK);
    assert!(metrics.headers[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("text/plain"));

    let refused = rig
        .call(
            "POST",
            "/api/log-level",
            Some(&admin),
            Some(json!({"filter": "!"})),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body["error"], "That is not a filter.");
    let set = rig
        .call(
            "POST",
            "/api/log-level",
            Some(&admin),
            Some(json!({"filter": "info,clasp_router=debug"})),
        )
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    assert_eq!(set.body["current"], "info,clasp_router=debug");
    assert_eq!(set.body["started"], "info");
    let read = rig.call("GET", "/api/log-level", Some(&admin), None).await;
    assert_eq!(read.status, StatusCode::OK);
    assert!(read.body["started"] == "info", "{}", read.body);

    let audit = rig.call("GET", "/api/audit", Some(&admin), None).await;
    assert!(
        audit.body.to_string().contains("set-log-level"),
        "{}",
        audit.body
    );
}

#[tokio::test]
async fn the_support_bundle_is_a_json_download_without_secrets() {
    let rig = rig("diag-bundle");
    rig.console.use_diagnostics(host());
    let admin = rig.admin().await;
    let reply = rig
        .call("GET", "/api/support-bundle", Some(&admin), None)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let disposition = reply.headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"clasp-support-"),
        "{disposition}"
    );
    assert_eq!(reply.body["product"], "clasp-test");
    assert_eq!(reply.body["checks"][0]["id"], "listener-websocket");
    assert_eq!(reply.body["metrics"], "clasp_sessions 2\n");
    let text = reply.body.to_string();
    assert!(!text.contains("s3cr3t"), "{text}");
    let audit = rig.call("GET", "/api/audit", Some(&admin), None).await;
    assert!(audit.body.to_string().contains("support-bundle"));
}
