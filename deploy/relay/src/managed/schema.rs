//! What the console may know about each of the relay's flags, read from
//! the relay's own parser so that it cannot drift from the command line.

use clap::{ArgAction, Command};
use serde::Serialize;

/// How a flag takes its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Given or not.
    Switch,
    /// Given once, with a value.
    One,
    /// Given once for each value.
    Many,
}

/// One flag of the relay.
#[derive(Clone, Debug, Serialize)]
pub struct Flag {
    /// The parser's name for it, for its matches.
    #[serde(skip)]
    pub id: String,
    /// `--ws-port`.
    pub flag: String,
    pub kind: Kind,
    /// Its help text.
    pub help: String,
    pub default: Option<String>,
    /// The values it accepts, when it names them.
    pub choices: Vec<String>,
    pub value_name: Option<String>,
    /// The environment variable it is also read from.
    pub env: Option<String>,
    /// Its value is never shown or written to the audit log.
    pub secret: bool,
    /// Changing it could keep people from the console, so the change goes
    /// back unless it is kept.
    pub risky: bool,
    /// Why the console does not change it, if it does not.
    pub fixed: Option<&'static str>,
}

/// Flags whose values are secret, or name a secret's file, beside those
/// whose environment values the parser hides. URLs can carry passwords.
const SECRET: &[&str] = &[
    "--admin-token",
    "--token-signing-key",
    "--nats-password",
    "--nats-token",
    "--nats-url",
    "--redis-url",
    "--federation-token",
    "--defra-url",
];

/// Flags set only where the relay is started.
fn fixed(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "--console" => {
            "Turning the console off from the console leaves no way back: change it where the \
             relay is started."
        }
        "--console-data" => {
            "The console keeps its settings in this folder: move it where the relay is started."
        }
        "--console-reset-password" => "Run once from a terminal to set a password.",
        "--console-safe-mode" => {
            "Given where the relay is started, to leave the settings set here out."
        }
        _ => return None,
    })
}

/// Every flag of `command` the console may show, in the parser's order.
pub fn flags(command: &Command) -> Vec<Flag> {
    let mut out = Vec::new();
    for arg in command.get_arguments() {
        let Some(long) = arg.get_long() else {
            continue;
        };
        let kind = match arg.get_action() {
            ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version => {
                continue
            }
            ArgAction::SetTrue | ArgAction::SetFalse => Kind::Switch,
            ArgAction::Append => Kind::Many,
            _ => Kind::One,
        };
        let flag = format!("--{long}");
        let help = arg
            .get_long_help()
            .or_else(|| arg.get_help())
            .map(|h| h.to_string())
            .unwrap_or_default();
        let default = match kind {
            Kind::Switch => None,
            _ => arg
                .get_default_values()
                .first()
                .map(|v| v.to_string_lossy().into_owned()),
        };
        out.push(Flag {
            id: arg.get_id().as_str().to_string(),
            secret: SECRET.contains(&flag.as_str()) || arg.is_hide_env_values_set(),
            risky: flag.starts_with("--console-"),
            fixed: fixed(&flag),
            kind,
            help,
            default,
            choices: arg
                .get_possible_values()
                .iter()
                .filter(|v| !v.is_hide_set())
                .map(|v| v.get_name().to_string())
                .collect(),
            value_name: arg
                .get_value_names()
                .and_then(|n| n.first())
                .map(|n| n.to_string()),
            env: arg.get_env().map(|e| e.to_string_lossy().into_owned()),
            flag,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Cli;
    use clap::CommandFactory;

    fn find<'a>(all: &'a [Flag], flag: &str) -> &'a Flag {
        all.iter().find(|f| f.flag == flag).unwrap()
    }

    #[test]
    fn flags_come_from_the_parser_with_their_kinds() {
        let all = flags(&Cli::command());
        assert_eq!(find(&all, "--ws-port").kind, Kind::One);
        assert_eq!(find(&all, "--ws-port").default.as_deref(), Some("7330"));
        assert_eq!(find(&all, "--verbose").kind, Kind::Switch);
        assert_eq!(find(&all, "--replay-pattern").kind, Kind::Many);
        assert_eq!(find(&all, "--nats-url").env.as_deref(), Some("NATS_URL"));
        assert!(find(&all, "--nats-password").secret);
        assert!(!find(&all, "--ws-port").secret);
        assert!(find(&all, "--console-bind").risky);
        assert!(find(&all, "--console").fixed.is_some());
        assert!(all
            .iter()
            .all(|f| f.flag != "--help" && f.flag != "--version"));
    }

    #[test]
    fn every_secret_the_settings_page_hides_is_secret_here() {
        let all = flags(&Cli::command());
        for flag in SECRET {
            assert!(all.iter().any(|f| f.flag == *flag), "{flag} is a flag");
        }
    }
}
