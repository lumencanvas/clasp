//! The app config on the console's App rules page: what is in force, a
//! write tried against it with the state held now, and a new file for the
//! next start. The relay reads `--app-config` once, at start.

use std::path::{Path, PathBuf};

use clasp_console::{AppView, CheckVerdict, HostAppConfig, TriedWrite};
use clasp_core::{Scope, SignalType, Value};
use clasp_router::RouterAdmin;

use crate::app_config::{AppConfig, Checked, Explained};

pub(super) struct AppRules {
    path: Option<PathBuf>,
    in_force: Option<AppConfig>,
    admin: RouterAdmin,
}

impl AppRules {
    pub(super) fn new(
        path: Option<PathBuf>,
        in_force: Option<AppConfig>,
        admin: RouterAdmin,
    ) -> Self {
        Self {
            path,
            in_force,
            admin,
        }
    }
}

/// Read `text` as the relay would at start: its own errors, then its
/// checks. The warnings it has, if it can be used.
fn read(text: &str) -> Result<(AppConfig, Vec<String>), String> {
    let config: AppConfig = serde_json::from_str(text).map_err(|e| e.to_string())?;
    config.validate()?;
    let warnings = config.warnings();
    Ok((config, warnings))
}

fn as_json(config: &AppConfig) -> Option<serde_json::Value> {
    serde_json::to_value(config).ok()
}

/// Write `text` to `path` whole or not at all.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".new");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

fn verdict(checked: Checked) -> CheckVerdict {
    CheckVerdict {
        passed: checked.passed,
        detail: checked.detail,
    }
}

fn tried(explained: Explained) -> TriedWrite {
    TriedWrite {
        rule: explained.rule,
        captures: explained.captures,
        pre_checks: explained.pre_checks.into_iter().map(verdict).collect(),
        checks: explained.checks.into_iter().map(verdict).collect(),
        skipped: explained.skipped,
        passed: explained.passed,
        told: explained.told,
        scopes: None,
        scope: None,
    }
}

impl HostAppConfig for AppRules {
    fn view(&self) -> AppView {
        let in_force = self.in_force.as_ref().and_then(as_json);
        let (file_changed, file_problem) = match &self.path {
            None => (false, None),
            Some(path) => match std::fs::read_to_string(path) {
                Err(e) => (
                    true,
                    Some(format!("{} cannot be read: {e}", path.display())),
                ),
                Ok(text) => match read(&text) {
                    Ok((now, _)) => (as_json(&now) != in_force, None),
                    Err(problem) => (true, Some(problem)),
                },
            },
        };
        AppView {
            file: self.path.as_ref().map(|p| p.display().to_string()),
            in_force,
            file_changed,
            file_problem,
            warnings: self
                .in_force
                .as_ref()
                .map(AppConfig::warnings)
                .unwrap_or_default(),
        }
    }

    fn try_write(
        &self,
        subject: Option<&str>,
        address: &str,
        value: serde_json::Value,
    ) -> TriedWrite {
        let Some(config) = &self.in_force else {
            return TriedWrite {
                passed: true,
                ..TriedWrite::default()
            };
        };
        let value = Value::from(value);
        let admin = &self.admin;
        let mut answer = tried(config.explain(subject, address, &value, &|at| admin.value(at)));
        // What a token from the sign-in endpoints would let them do, as the
        // auth endpoints expand the templates.
        if let (Some(user), false) = (subject, config.scopes.is_empty()) {
            let scopes: Vec<String> = config
                .scopes
                .iter()
                .map(|t| t.replace("{userId}", user))
                .collect();
            answer.scope = scopes
                .iter()
                .find(|s| Scope::parse(s).is_ok_and(|s| s.allows_write(address, SignalType::Param)))
                .cloned();
            answer.scopes = Some(scopes);
        }
        answer
    }

    fn check(&self, text: &str) -> Result<Vec<String>, String> {
        read(text).map(|(_, warnings)| warnings)
    }

    fn save(&self, text: &str) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Err(
                "This relay was started without --app-config: give it one in Settings first."
                    .into(),
            );
        };
        read(text)?;
        write_whole(path, text).map_err(|e| format!("{} could not be written: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(dir: &Path, text: &str) -> AppRules {
        let path = dir.join("app.json");
        std::fs::write(&path, text).unwrap();
        let (config, _) = read(text).unwrap();
        let router = clasp_router::Router::new(clasp_router::RouterConfig::default());
        AppRules::new(Some(path), Some(config), router.admin())
    }

    const OWNED: &str = r#"{"scopes": ["read:/app/**", "write:/app/{userId}/**"],
        "write_rules": [{"path": "/app/{u}/**",
        "checks": [{"type": "segment_equals_session", "segment": "u"}]}]}"#;

    #[test]
    fn the_page_sees_what_is_in_force_and_a_changed_file() {
        let dir = tempfile::tempdir().unwrap();
        let app = rules(dir.path(), OWNED);
        let view = app.view();
        assert!(!view.file_changed);
        assert_eq!(view.in_force.unwrap()["write_rules"][0]["mode"], "all");

        app.save(r#"{"scopes": ["read:/app/**"]}"#).unwrap();
        let view = app.view();
        assert!(view.file_changed, "the file waits for the next start");
        assert!(view.file_problem.is_none());
        assert!(!dir.path().join("app.json.new").exists());

        std::fs::write(dir.path().join("app.json"), "{nope").unwrap();
        assert!(app.view().file_problem.is_some());
    }

    #[test]
    fn a_bad_config_is_not_saved_and_a_write_is_tried_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let app = rules(dir.path(), OWNED);
        let refused = r#"{"snapshot_visibility": [{"unless_set": "/x", "visible": false}]}"#;
        assert!(app.check(refused).is_err());
        assert!(app.save(refused).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("app.json")).unwrap(),
            OWNED
        );

        let mine = app.try_write(Some("ann"), "/app/ann/x", serde_json::json!(1));
        assert!(mine.passed);
        assert_eq!(mine.scope.as_deref(), Some("write:/app/ann/**"));
        assert_eq!(mine.scopes.as_ref().map(Vec::len), Some(2));
        let theirs = app.try_write(Some("ann"), "/app/bob/x", serde_json::json!(1));
        assert!(!theirs.passed);
        assert_eq!(theirs.rule, Some(0));
        assert_eq!(theirs.scope, None, "no scope of ann's lets her write bob's");
        assert_eq!(app.admin.value("/app/ann/x"), None, "nothing was written");
    }
}
