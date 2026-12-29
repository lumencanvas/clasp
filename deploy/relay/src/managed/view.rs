//! The settings page's view of the relay: every flag with its value now
//! (secrets left out), where that value comes from, and the change being
//! tried or the last one that failed, by flag.

use clap::parser::ValueSource;
use clap::CommandFactory;
use serde_json::{json, Value};

use super::file::Managed;
use super::host::ManagedHost;
use super::merge::{Held, Settings};
use super::restart;
use super::schema::Kind;
use crate::config::Cli;

/// The flags whose held value differs between `a` and `b`.
fn differ(a: &Settings, b: &Settings) -> Vec<String> {
    let mut out: Vec<String> = a
        .keys()
        .chain(b.keys())
        .filter(|f| a.get(*f) != b.get(*f))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn view(host: &ManagedHost, managed: &Managed) -> Value {
    let matches = Cli::command().try_get_matches_from(&host.full).ok();
    let labels = crate::console::setting_labels();
    let mut settings = Vec::new();
    // The settings page's own rows first, in its order; the rest after.
    let mut order: Vec<&super::schema::Flag> = labels
        .iter()
        .filter_map(|(flag, _, _)| host.flags.iter().find(|f| f.flag == *flag))
        .collect();
    for flag in &host.flags {
        if !order.iter().any(|f| f.flag == flag.flag) {
            order.push(flag);
        }
    }
    for flag in order {
        let (section, label) = labels
            .iter()
            .find(|(f, _, _)| *f == flag.flag)
            .map(|(_, s, l)| (s.to_string(), l.to_string()))
            .or_else(|| {
                super::labels::find(&flag.flag).map(|(s, l)| (s.to_string(), l.to_string()))
            })
            .unwrap_or_else(|| {
                let first = flag.help.split(['.', '\n']).next().unwrap_or("").trim();
                ("Other".to_string(), first.to_string())
            });
        let source = matches.as_ref().and_then(|m| m.value_source(&flag.id));
        let raw: Vec<String> = matches
            .as_ref()
            .and_then(|m| m.get_raw(&flag.id))
            .into_iter()
            .flatten()
            .map(|v| v.to_string_lossy().into_owned())
            .collect();
        let value = match flag.kind {
            Kind::Switch => json!(raw.first().map(String::as_str) == Some("true")),
            Kind::One => raw.first().map(|v| json!(v)).unwrap_or(Value::Null),
            Kind::Many => json!(raw),
        };
        let set = !matches!(source, None | Some(ValueSource::DefaultValue));
        let from = if host.held.contains_key(&flag.flag) {
            "console"
        } else {
            match source {
                Some(ValueSource::CommandLine) => "command line",
                Some(ValueSource::EnvVariable) => "environment",
                Some(ValueSource::DefaultValue) => "default",
                _ => "not set",
            }
        };
        let mut row = serde_json::to_value(flag).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut row {
            map.insert("section".into(), json!(section));
            map.insert("label".into(), json!(label));
            map.insert(
                "value".into(),
                if flag.secret { Value::Null } else { value },
            );
            map.insert("set".into(), json!(set));
            map.insert("source".into(), json!(from));
            map.insert(
                "in_console".into(),
                json!(managed.active.contains_key(&flag.flag)),
            );
            // Saved in the console but not in force: in safe mode, or when
            // the saved settings did not start.
            let saved = managed.active.get(&flag.flag);
            if let Some(saved) = saved.filter(|s| host.held.get(&flag.flag) != Some(*s)) {
                map.insert("saved".into(), json!(shown(saved, flag.secret)));
            }
        }
        settings.push(row);
    }
    let trial = managed.trial.as_ref().map(|t| {
        json!({
            "by": t.by,
            "at": t.at,
            "keep_within": t.keep_within,
            "keep_by": t.keep_by,
            "started": t.started,
            "running": host.trial_at == Some(t.at),
            "changed": differ(&managed.active, &t.settings),
        })
    });
    let failed = managed.failed.as_ref().map(|f| {
        json!({
            "by": f.by,
            "at": f.at,
            "error": f.error,
            "changed": differ(&managed.active, &f.settings),
        })
    });
    json!({
        "started_at": host.started_at,
        "can_restart": restart::supported(),
        "safe_mode": host.safe_mode,
        "notes": host.notes,
        "trial": trial,
        "failed": failed,
        "settings": settings,
    })
}

/// A value saved in the console, as the page shows it.
fn shown(saved: &Option<Held>, secret: bool) -> String {
    match saved {
        None | Some(Held::Switch(false)) => "off".into(),
        Some(_) if secret => "a value".into(),
        Some(Held::Switch(true)) => "on".into(),
        Some(Held::One(v)) => v.clone(),
        Some(Held::Many(v)) => v.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differing_flags_are_listed_once() {
        let a: Settings = [
            ("--a".to_string(), Some(Held::One("1".into()))),
            ("--b".to_string(), None),
        ]
        .into_iter()
        .collect();
        let b: Settings = [
            ("--a".to_string(), Some(Held::One("2".into()))),
            ("--c".to_string(), Some(Held::Switch(true))),
        ]
        .into_iter()
        .collect();
        assert_eq!(differ(&a, &b), ["--a", "--b", "--c"]);
    }
}
