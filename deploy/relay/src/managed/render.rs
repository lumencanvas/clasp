//! The settings a relay would start on, written out to start it that way
//! elsewhere: a command line, a docker compose service and a systemd unit.
//! Secret values are placeholders; values read from the environment are
//! named, not shown.

use clap::parser::ValueSource;
use clap::ArgMatches;

use super::schema::{Flag, Kind};

/// One flag as given on the command line.
struct Given<'a> {
    flag: &'a Flag,
    values: Vec<String>,
}

/// The flags given on the command line, and the environment variables
/// read, in the parser's order.
fn given<'a>(flags: &'a [Flag], matches: &ArgMatches) -> (Vec<Given<'a>>, Vec<String>) {
    let mut out = Vec::new();
    let mut env = Vec::new();
    for flag in flags {
        match matches.value_source(&flag.id) {
            Some(ValueSource::CommandLine) => {}
            Some(ValueSource::EnvVariable) => {
                env.extend(flag.env.clone());
                continue;
            }
            _ => continue,
        }
        let raw: Vec<String> = matches
            .get_raw(&flag.id)
            .into_iter()
            .flatten()
            .map(|v| v.to_string_lossy().into_owned())
            .collect();
        let values = match flag.kind {
            Kind::Switch if raw.first().map(String::as_str) == Some("true") => Vec::new(),
            Kind::Switch => continue,
            _ if flag.secret => vec![format!("<{}>", flag.flag.trim_start_matches("--"))],
            _ => raw,
        };
        out.push(Given { flag, values });
    }
    (out, env)
}

/// `value` as a shell reads it back.
fn quote(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=,@%+-".contains(c));
    // A secret's placeholder, to be replaced, is kept readable.
    let placeholder = value.len() > 2
        && value.starts_with('<')
        && value.ends_with('>')
        && value[1..value.len() - 1]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if plain || placeholder {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// Each flag and value as separate words.
fn words(given: &[Given]) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for g in given {
        if g.values.is_empty() {
            out.push(vec![g.flag.flag.clone()]);
        }
        for v in &g.values {
            out.push(vec![g.flag.flag.clone(), v.clone()]);
        }
    }
    out
}

fn shell_lines(given: &[Given]) -> Vec<String> {
    words(given)
        .into_iter()
        .map(|w| w.iter().map(|x| quote(x)).collect::<Vec<_>>().join(" "))
        .collect()
}

pub fn command_line(flags: &[Flag], matches: &ArgMatches) -> String {
    let (given, env) = given(flags, matches);
    let mut text = std::iter::once("clasp-relay".to_string())
        .chain(shell_lines(&given))
        .collect::<Vec<_>>()
        .join(" \\\n  ");
    if !env.is_empty() {
        text.push_str(&format!(
            "\n# Also read from the environment: {}",
            env.join(", ")
        ));
    }
    text
}

/// A compose service; `ports` are the (port, protocol) pairs to publish.
pub fn compose(flags: &[Flag], matches: &ArgMatches, ports: &[(u16, &str)]) -> String {
    let (given, env) = given(flags, matches);
    let json = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut text = String::from(
        "services:\n  relay:\n    image: ghcr.io/lumencanvas/clasp-relay:latest\n    restart: \
         unless-stopped\n",
    );
    let all = words(&given);
    if !all.is_empty() {
        text.push_str("    command:\n");
        for word in all.iter().flatten() {
            text.push_str(&format!("      - {}\n", json(word)));
        }
    }
    if !env.is_empty() {
        text.push_str("    environment:\n");
        for name in &env {
            text.push_str(&format!("      - {name}\n"));
        }
    }
    if !ports.is_empty() {
        text.push_str("    ports:\n");
        for (port, protocol) in ports {
            let suffix = if *protocol == "udp" { "/udp" } else { "" };
            text.push_str(&format!("      - \"{port}:{port}{suffix}\"\n"));
        }
    }
    text
}

pub fn systemd(flags: &[Flag], matches: &ArgMatches) -> String {
    let (given, env) = given(flags, matches);
    let mut text = String::from(
        "[Unit]\nDescription=CLASP relay\nAfter=network-online.target\n\
         Wants=network-online.target\n\n[Service]\n",
    );
    if !env.is_empty() {
        text.push_str(&format!(
            "# Set {} in this file, readable by root only:\nEnvironmentFile=/etc/clasp/relay.env\n",
            env.join(", ")
        ));
    }
    let args = std::iter::once("/usr/local/bin/clasp-relay".to_string())
        .chain(shell_lines(&given))
        .collect::<Vec<_>>()
        .join(" \\\n  ");
    text.push_str(&format!(
        "ExecStart={args}\nRestart=on-failure\nDynamicUser=yes\nStateDirectory=clasp\n\
         WorkingDirectory=/var/lib/clasp\n\n[Install]\nWantedBy=multi-user.target\n"
    ));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Cli;
    use crate::managed::schema::flags;
    use clap::CommandFactory;

    fn matches(args: &[&str]) -> ArgMatches {
        Cli::command()
            .try_get_matches_from(std::iter::once("clasp-relay").chain(args.iter().copied()))
            .unwrap()
    }

    #[test]
    fn only_what_was_given_is_written_and_secrets_are_placeholders() {
        let all = flags(&Cli::command());
        let m = matches(&[
            "--ws-port",
            "7444",
            "--verbose",
            "--name",
            "Stage left",
            "--nats-password",
            "hunter2",
            "--replay-pattern",
            "/cue/**",
            "--replay-pattern",
            "/go/**",
        ]);
        let line = command_line(&all, &m);
        assert!(line.contains("--ws-port 7444"), "{line}");
        assert!(line.contains("--verbose"));
        assert!(line.contains("--name 'Stage left'"));
        assert!(line.contains("--nats-password <nats-password>"));
        assert!(line.contains("--replay-pattern '/cue/**' \\\n  --replay-pattern '/go/**'"));
        assert!(!line.contains("hunter2"));
        assert!(!line.contains("--max-sessions"), "defaults are left out");
        let compose = compose(&all, &m, &[(7444, "tcp"), (9000, "udp")]);
        assert!(compose.contains("      - \"Stage left\"\n"), "{compose}");
        assert!(compose.contains("\"9000:9000/udp\""));
        assert!(!compose.contains("hunter2"));
        let unit = systemd(&all, &m);
        assert!(unit.contains("ExecStart=/usr/local/bin/clasp-relay \\\n  --ws-port 7444"));
    }

    #[test]
    fn a_quote_in_a_value_survives_the_shell() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("/a/b"), "/a/b");
    }
}
