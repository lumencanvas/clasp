//! Checking a change before it is tried: the held settings it makes, the
//! command line they give, the relay's own parser and startup checks on
//! it, and whether each new listening address is free.

use std::ffi::OsString;

use clap::{CommandFactory, Parser};
use clasp_console::{Change, Changes, Checked};

use super::merge::{self, Held, Settings};
use super::render;
use super::schema::{Flag, Kind};
use crate::config::{Cli, RelayConfig};

/// The settings a change makes, from the settings in force.
#[derive(Debug, PartialEq)]
pub struct Proposal {
    pub settings: Settings,
    /// Flags the change touches.
    pub changed: Vec<String>,
}

/// A value from the page as the flag holds it. Null holds it off.
fn held(flag: &Flag, value: &serde_json::Value) -> Result<Option<Held>, String> {
    use serde_json::Value as J;
    let text = |v: &J| match v {
        J::String(s) => Ok(s.clone()),
        J::Number(n) => Ok(n.to_string()),
        _ => Err(format!("{}: give a value as text", flag.flag)),
    };
    Ok(match (flag.kind, value) {
        (_, J::Null) => None,
        (Kind::Switch, J::Bool(on)) => Some(Held::Switch(*on)),
        (Kind::Switch, _) => return Err(format!("{} is on or off", flag.flag)),
        (Kind::One, v) => Some(Held::One(text(v)?)),
        (Kind::Many, J::Array(items)) if items.is_empty() => None,
        (Kind::Many, J::Array(items)) => Some(Held::Many(
            items.iter().map(text).collect::<Result<_, _>>()?,
        )),
        (Kind::Many, v) => Some(Held::Many(vec![text(v)?])),
    })
}

/// Put `changes` over `base`.
pub fn propose(
    flags: &[Flag],
    base: &Settings,
    changes: &Changes,
) -> Result<Proposal, Vec<String>> {
    let mut settings = base.clone();
    let mut errors = Vec::new();
    let mut changed = Vec::new();
    for (name, change) in changes {
        let Some(flag) = flags.iter().find(|f| f.flag == *name) else {
            errors.push(format!("{name}: the relay has no such setting"));
            continue;
        };
        if let Some(why) = flag.fixed {
            errors.push(format!("{name}: {why}"));
            continue;
        }
        match change {
            Change::Reset => {
                settings.remove(name);
            }
            Change::Set(value) => match held(flag, value) {
                Ok(v) => {
                    settings.insert(name.clone(), v);
                }
                Err(e) => {
                    errors.push(e);
                    continue;
                }
            },
        }
        if settings.get(name) != base.get(name) {
            changed.push(name.clone());
        }
    }
    if errors.is_empty() {
        Ok(Proposal { settings, changed })
    } else {
        Err(errors)
    }
}

/// The first lines of a parser error, without the usage and the hint.
fn parse_error(e: clap::Error) -> String {
    let text = e.to_string();
    let text = text.split("\n\nUsage:").next().unwrap_or(&text);
    let text = text.split("\n\n  tip:").next().unwrap_or(text);
    text.trim().trim_start_matches("error: ").to_string()
}

/// The command line and configuration `settings` give, or why they do not
/// parse.
pub fn parse(args: &[OsString], settings: &Settings) -> Result<(Vec<OsString>, Cli), String> {
    let merged = merge::merge(&Cli::command(), &args[1..], settings)?;
    let full: Vec<OsString> = args[..1].iter().cloned().chain(merged).collect();
    let cli = Cli::try_parse_from(&full).map_err(parse_error)?;
    Ok((full, cli))
}

/// What the running relay is listening at, as (protocol, address).
pub type Bound = Vec<(String, String)>;

/// Whether the relay could listen at each address it would newly use.
fn binds(new: &Bound, now: &Bound, errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    for (name, (protocol, address)) in new.iter().map(|(n, a)| (n, split(a))) {
        if now.iter().any(|(_, a)| split(a) == (protocol, address)) {
            continue;
        }
        let Some(at) = socket(address) else {
            continue;
        };
        let free = match protocol {
            "udp" => std::net::UdpSocket::bind(at).map(drop),
            _ => std::net::TcpListener::bind(at).map(drop),
        };
        if let Err(e) = free {
            let held_here = now.iter().any(|(_, a)| {
                let (_, mine) = split(a);
                socket(mine).map(|m| m.port()) == Some(at.port())
            });
            if held_here {
                warnings.push(format!(
                    "{name} moves to {address}, which this relay uses now: it is free once the \
                     relay restarts"
                ));
            } else {
                errors.push(format!("{name} cannot listen at {address}: {e}"));
            }
        }
    }
}

fn split(entry: &str) -> (&str, &str) {
    entry.split_once(' ').unwrap_or(("tcp", entry))
}

fn socket(address: &str) -> Option<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    address.parse().ok().or_else(|| {
        let (host, port) = address.rsplit_once(':')?;
        let port: u16 = port.parse().ok()?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        (host, port).to_socket_addrs().ok()?.next()
    })
}

/// The listeners `config` names, as `protocol address` by name.
pub fn bound(config: &RelayConfig) -> Bound {
    crate::console::listeners(config)
        .into_iter()
        .map(|l| (l.name, format!("{} {}", l.protocol, l.address)))
        .collect()
}

/// Check `changes` over `base` for a relay started with `args` and
/// listening at `now`. Returns what was found and, if it would start, the
/// settings to try.
pub fn check(
    flags: &[Flag],
    args: &[OsString],
    base: &Settings,
    now: &Bound,
    changes: &Changes,
) -> (Checked, Option<Proposal>) {
    let mut checked = Checked::default();
    let proposal = match propose(flags, base, changes) {
        Ok(p) => p,
        Err(errors) => {
            checked.errors = errors;
            return (checked, None);
        }
    };
    // Every secret given is named as one, a value given again unchanged
    // too: the audit log says what is secret from this, not from what
    // changed.
    for name in changes.keys() {
        if flags.iter().any(|f| f.flag == *name && f.secret) && !checked.secret.contains(name) {
            checked.secret.push(name.clone());
        }
    }
    for name in &proposal.changed {
        let Some(flag) = flags.iter().find(|f| f.flag == *name) else {
            continue;
        };
        if flag.risky {
            checked.risky.push(name.clone());
        }
        let off = matches!(proposal.settings.get(name), Some(None) | None);
        if let (true, Some(env)) = (off, &flag.env) {
            if std::env::var_os(env).is_some() {
                checked.errors.push(format!(
                    "{name} is also read from {env}, which is set where the relay runs: unset it \
                     there to turn it off"
                ));
            }
        }
    }
    let (full, cli) = match parse(args, &proposal.settings) {
        Ok(parsed) => parsed,
        Err(e) => {
            checked.errors.push(e);
            return (checked, None);
        }
    };
    let matches = Cli::command().try_get_matches_from(&full).ok();
    if let Some(matches) = &matches {
        checked.command_line = render::command_line(flags, matches);
    }
    let mut config = match RelayConfig::try_from(cli) {
        Ok(config) => config,
        Err(e) => {
            checked.errors.push(e);
            return (checked, None);
        }
    };
    match config.read_as_4x() {
        Ok(warnings) => checked.warnings.extend(warnings),
        Err(e) => checked.errors.push(e),
    }
    if let Err(e) = config.validate_startup() {
        checked.errors.push(e);
    }
    match config.preflight() {
        Ok(warnings) => checked.warnings.extend(warnings),
        Err(e) => checked.errors.push(e),
    }
    checked
        .errors
        .extend(super::paths::check(&config, &proposal.changed));
    let listening = bound(&config);
    binds(&listening, now, &mut checked.errors, &mut checked.warnings);
    if let Some(matches) = &matches {
        // A listener on loopback is not reachable from outside a container.
        let ports: Vec<(u16, &str)> = listening
            .iter()
            .filter_map(|(_, entry)| {
                let (protocol, address) = split(entry);
                let at = socket(address)?;
                (!at.ip().is_loopback()).then_some((at.port(), protocol))
            })
            .collect();
        checked.compose = render::compose(flags, matches, &ports);
        checked.systemd = render::systemd(flags, matches);
    }
    if proposal.changed.is_empty() && checked.errors.is_empty() {
        checked
            .warnings
            .push("Nothing changes: these are the settings in force.".into());
    }
    let ok = checked.errors.is_empty();
    (checked, ok.then_some(proposal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::schema::flags;

    fn args(extra: &[&str]) -> Vec<OsString> {
        ["clasp-relay"]
            .iter()
            .chain(extra)
            .map(OsString::from)
            .collect()
    }

    /// What a relay started on `args` listens at.
    fn running(args: &[OsString]) -> Bound {
        bound(&RelayConfig::try_from(Cli::try_parse_from(args).unwrap()).unwrap())
    }

    fn change(pairs: &[(&str, Change)]) -> Changes {
        pairs
            .iter()
            .map(|(f, c)| (f.to_string(), c.clone()))
            .collect()
    }

    #[test]
    fn a_change_is_held_by_kind_and_reset_drops_it() {
        let all = flags(&Cli::command());
        let base: Settings = [("--name".to_string(), Some(Held::One("a".into())))]
            .into_iter()
            .collect();
        let p = propose(
            &all,
            &base,
            &change(&[
                ("--ws-port", Change::Set(serde_json::json!(7444))),
                ("--verbose", Change::Set(serde_json::json!(true))),
                (
                    "--replay-pattern",
                    Change::Set(serde_json::json!(["/cue/**"])),
                ),
                ("--name", Change::Reset),
            ]),
        )
        .unwrap();
        assert_eq!(
            p.settings.get("--ws-port"),
            Some(&Some(Held::One("7444".into())))
        );
        assert_eq!(p.settings.get("--verbose"), Some(&Some(Held::Switch(true))));
        assert!(!p.settings.contains_key("--name"));
        assert_eq!(p.changed.len(), 4);
    }

    #[test]
    fn unknown_fixed_and_wrong_kinds_are_refused() {
        let all = flags(&Cli::command());
        let errors = propose(
            &all,
            &Settings::new(),
            &change(&[
                ("--no-such", Change::Reset),
                ("--console", Change::Set(serde_json::json!(false))),
                ("--verbose", Change::Set(serde_json::json!("yes"))),
            ]),
        )
        .unwrap_err();
        assert_eq!(errors.len(), 3, "{errors:?}");
    }

    #[test]
    fn the_relays_own_checks_refuse_what_would_not_start() {
        let all = flags(&Cli::command());
        let (checked, proposal) = check(
            &all,
            &args(&[]),
            &Settings::new(),
            &Bound::new(),
            &change(&[("--ws-port", Change::Set(serde_json::json!("seventy")))]),
        );
        assert!(proposal.is_none());
        assert!(
            checked.errors[0].contains("--ws-port"),
            "{:?}",
            checked.errors
        );

        let (checked, proposal) = check(
            &all,
            &args(&[]),
            &Settings::new(),
            &Bound::new(),
            &change(&[("--nats-user", Change::Set(serde_json::json!("me")))]),
        );
        assert!(proposal.is_none(), "a NATS user needs a URL and a password");
        assert!(!checked.errors.is_empty());
    }

    #[test]
    fn a_taken_port_is_refused_and_a_free_one_passes() {
        let all = flags(&Cli::command());
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let started = args(&["--host", "127.0.0.1"]);
        let (checked, proposal) = check(
            &all,
            &started,
            &Settings::new(),
            &running(&started),
            &change(&[("--ws-port", Change::Set(serde_json::json!(port)))]),
        );
        assert!(proposal.is_none());
        assert!(
            checked.errors.iter().any(|e| e.contains("cannot listen")),
            "{:?}",
            checked.errors
        );
        drop(taken);
        let (checked, proposal) = check(
            &all,
            &started,
            &Settings::new(),
            &running(&started),
            &change(&[("--ws-port", Change::Set(serde_json::json!(port)))]),
        );
        assert!(proposal.is_some(), "{:?}", checked.errors);
        assert!(checked.command_line.contains(&format!("--ws-port {port}")));
    }

    #[test]
    fn a_secret_is_named_but_never_shown() {
        let all = flags(&Cli::command());
        let (checked, _) = check(
            &all,
            &args(&[]),
            &Settings::new(),
            &Bound::new(),
            &change(&[(
                "--federation-token",
                Change::Set(serde_json::json!("s3cret-value")),
            )]),
        );
        assert_eq!(checked.secret, ["--federation-token"]);
        for text in [&checked.command_line, &checked.compose, &checked.systemd] {
            assert!(!text.contains("s3cret-value"), "{text}");
        }
    }

    /// A secret given again unchanged is still named as one, so the audit
    /// log does not print it as an ordinary value.
    #[test]
    fn a_secret_given_again_unchanged_is_named() {
        let all = flags(&Cli::command());
        let mut base = Settings::new();
        base.insert(
            "--federation-token".into(),
            Some(super::super::merge::Held::One("s3cret-value".into())),
        );
        let (checked, _) = check(
            &all,
            &args(&[]),
            &base,
            &Bound::new(),
            &change(&[(
                "--federation-token",
                Change::Set(serde_json::json!("s3cret-value")),
            )]),
        );
        assert_eq!(checked.secret, ["--federation-token"]);
    }
}
