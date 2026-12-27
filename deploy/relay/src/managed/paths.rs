//! The files a change names, checked before the relay restarts on it: a
//! file the relay reads at start must be there, and the folder of one it
//! makes must exist. Only the flags the change sets are checked, so a file
//! that went missing since the start does not hold up other changes.

use crate::config::RelayConfig;
use std::path::{Path, PathBuf};

/// Files read at start.
fn read(c: &RelayConfig) -> Vec<(&'static str, Vec<PathBuf>)> {
    let one = |p: &Option<PathBuf>| p.iter().cloned().collect::<Vec<_>>();
    vec![
        ("--cert", one(&c.cert)),
        ("--key", one(&c.key)),
        ("--rules", one(&c.rules)),
        ("--lenses", one(&c.lenses)),
        ("--token-signing-key", one(&c.token_signing_key)),
        ("--token-verify-key", c.token_verify_key.clone()),
        ("--trust-anchor", c.trust_anchor.clone()),
        ("--nats-creds", one(&c.nats_creds)),
        ("--nats-tls-ca", one(&c.nats_tls_ca)),
    ]
}

/// Files made at start when missing.
fn made(c: &RelayConfig) -> Vec<(&'static str, Vec<PathBuf>)> {
    let one = |p: &Option<PathBuf>| p.iter().cloned().collect::<Vec<_>>();
    vec![
        ("--journal", one(&c.journal)),
        ("--persist", one(&c.persist)),
        ("--registry-db", one(&c.registry_db)),
        ("--auth-db", vec![PathBuf::from(&c.auth_db)]),
        ("--bridges", one(&c.bridges)),
    ]
}

fn folder(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// What is wrong with the files of the flags in `changed`.
pub(super) fn check(config: &RelayConfig, changed: &[String]) -> Vec<String> {
    let set = |flag: &str| changed.iter().any(|c| c == flag);
    let mut errors = Vec::new();
    for (flag, paths) in read(config) {
        for path in paths.iter().filter(|_| set(flag)) {
            if !path.is_file() || std::fs::File::open(path).is_err() {
                errors.push(format!(
                    "{flag}: there is no file the relay can read at {}",
                    path.display()
                ));
            }
        }
    }
    for (flag, paths) in made(config) {
        for path in paths.iter().filter(|_| set(flag)) {
            if path.is_dir() {
                errors.push(format!(
                    "{flag}: {} is a folder; name a file in it",
                    path.display()
                ));
            } else if !folder(path).is_dir() {
                errors.push(format!(
                    "{flag}: the folder {} does not exist",
                    folder(path).display()
                ));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn config(extra: &[&str]) -> RelayConfig {
        let args = ["clasp-relay"].iter().chain(extra);
        RelayConfig::try_from(crate::config::Cli::try_parse_from(args).unwrap()).unwrap()
    }

    #[test]
    fn missing_files_and_folders_are_named_only_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("journal.db");
        let rules = dir.path().join("rules.json");
        std::fs::write(&rules, "{\"rules\": []}").unwrap();
        let (here, rules) = (here.to_str().unwrap(), rules.to_str().unwrap());
        let changed = |flags: &[&str]| flags.iter().map(|f| f.to_string()).collect::<Vec<_>>();

        let good = config(&["--journal", here, "--rules", rules]);
        assert!(check(&good, &changed(&["--journal", "--rules"])).is_empty());

        let bad = config(&[
            "--journal",
            "/no-such-folder/journal.db",
            "--rules",
            "/no-such-folder/rules.json",
            "--persist",
            dir.path().to_str().unwrap(),
        ]);
        let errors = check(&bad, &changed(&["--journal", "--rules", "--persist"]));
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].starts_with("--rules: there is no file"));
        assert!(errors[1].contains("the folder /no-such-folder does not exist"));
        assert!(errors[2].contains("is a folder"));
        // Set before and left alone: not this change's doing.
        assert!(check(&bad, &changed(&["--name"])).is_empty());
    }
}
