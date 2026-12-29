//! Put the settings held in the console over the relay's command line.
//! Each flag held there replaces every occurrence of that flag on the
//! command line (its long name, aliases and short form, `--x v`, `--x=v`,
//! `-x v`, `-xv` and inside a cluster such as `-vp 7331`); flags not held
//! keep the command line's value.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;

use clap::Command;
use serde::{Deserialize, Serialize};

/// A value held for one flag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Held {
    /// A flag that takes no value: given or not.
    Switch(bool),
    /// A flag given once with this value.
    One(String),
    /// A flag given once for each of these values.
    Many(Vec<String>),
}

/// Flags held in the console, by long name with its dashes (`--ws-port`).
/// `None` holds the flag off: removed from the command line, nothing put
/// in its place.
pub type Settings = BTreeMap<String, Option<Held>>;

/// How the command line spells one flag.
#[derive(Clone)]
struct Spelling {
    long: String,
    takes_value: bool,
}

/// Every spelling of every flag of `command`: long names and aliases by
/// name, short forms by letter.
fn spellings(command: &Command) -> (HashMap<String, Spelling>, HashMap<char, Spelling>) {
    let mut longs = HashMap::new();
    let mut shorts = HashMap::new();
    for arg in command.get_arguments() {
        let Some(long) = arg.get_long() else {
            continue;
        };
        let spelling = Spelling {
            long: format!("--{long}"),
            takes_value: arg.get_action().takes_values(),
        };
        longs.insert(long.to_string(), spelling.clone());
        for alias in arg.get_all_aliases().unwrap_or_default() {
            longs.insert(alias.to_string(), spelling.clone());
        }
        if let Some(short) = arg.get_short() {
            shorts.insert(short, spelling.clone());
        }
        for short in arg.get_all_short_aliases().unwrap_or_default() {
            shorts.insert(short, spelling.clone());
        }
    }
    (longs, shorts)
}

/// Check that each held flag is one `command` has, with a value of the
/// kind it takes.
pub fn check(command: &Command, held: &Settings) -> Result<(), String> {
    let (longs, _) = spellings(command);
    for (flag, value) in held {
        let name = flag
            .strip_prefix("--")
            .ok_or_else(|| format!("{flag}: a setting is named by its long flag"))?;
        let spelling = longs
            .get(name)
            .filter(|s| s.long == *flag)
            .ok_or_else(|| format!("{flag}: the relay has no such setting"))?;
        match (value, spelling.takes_value) {
            (None, _) => {}
            (Some(Held::Switch(_)), false) => {}
            (Some(Held::Switch(_)), true) => {
                return Err(format!("{flag} takes a value, not on or off"))
            }
            (Some(_), false) => return Err(format!("{flag} is on or off, not a value")),
            (Some(_), true) => {}
        }
    }
    Ok(())
}

/// `args` (without the program name) with `held` put over them.
pub fn merge(
    command: &Command,
    args: &[OsString],
    held: &Settings,
) -> Result<Vec<OsString>, String> {
    check(command, held)?;
    let (longs, shorts) = spellings(command);
    let is_held = |s: &Spelling| held.contains_key(&s.long);
    let mut out = Vec::with_capacity(args.len());
    let mut tail = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let Some(text) = arg.to_str() else {
            out.push(arg.clone());
            continue;
        };
        if text == "--" {
            // Held flags go before it, or they would be read as values.
            tail.push(arg.clone());
            tail.extend(rest.by_ref().cloned());
            break;
        }
        if let Some(body) = text.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((name, _)) => (name, true),
                None => (body, false),
            };
            match longs.get(name) {
                Some(spelling) if is_held(spelling) => {
                    if spelling.takes_value && !inline {
                        rest.next();
                    }
                }
                _ => out.push(arg.clone()),
            }
            continue;
        }
        if text.len() > 1 && text.starts_with('-') {
            // A cluster of short flags; the first that takes a value takes
            // the rest of the cluster, or the next argument.
            let mut kept = String::from("-");
            let mut drop_next = false;
            let mut keep_next = false;
            for (at, letter) in text[1..].char_indices() {
                let Some(spelling) = shorts.get(&letter) else {
                    kept.push_str(&text[1 + at..]);
                    break;
                };
                if spelling.takes_value {
                    let value = &text[1 + at + letter.len_utf8()..];
                    let value = value.strip_prefix('=').unwrap_or(value);
                    if is_held(spelling) {
                        drop_next = value.is_empty();
                    } else {
                        kept.push(letter);
                        kept.push_str(&text[1 + at + letter.len_utf8()..]);
                        keep_next = value.is_empty();
                    }
                    break;
                }
                if !is_held(spelling) {
                    kept.push(letter);
                }
            }
            if kept.len() > 1 {
                out.push(OsString::from(kept));
            }
            if drop_next {
                rest.next();
            } else if keep_next {
                if let Some(value) = rest.next() {
                    out.push(value.clone());
                }
            }
            continue;
        }
        out.push(arg.clone());
    }
    for (flag, value) in held {
        match value {
            None | Some(Held::Switch(false)) => {}
            Some(Held::Switch(true)) => out.push(OsString::from(flag)),
            Some(Held::One(value)) => out.push(OsString::from(format!("{flag}={value}"))),
            Some(Held::Many(values)) => {
                for value in values {
                    out.push(OsString::from(format!("{flag}={value}")));
                }
            }
        }
    }
    out.extend(tail);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn command() -> Command {
        crate::config::Cli::command()
    }

    fn args(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    fn text(args: &[OsString]) -> String {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn held(pairs: &[(&str, Option<Held>)]) -> Settings {
        pairs
            .iter()
            .map(|(flag, value)| (flag.to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn a_held_flag_replaces_every_spelling_of_it() {
        let set = held(&[("--ws-port", Some(Held::One("7444".into())))]);
        for line in [
            "--ws-port 7331 --console",
            "--ws-port=7331 --console",
            "--port 7331 --console",
            "-p 7331 --console",
            "-p7331 --console",
            "-p=7331 --console",
        ] {
            let merged = merge(&command(), &args(line), &set).unwrap();
            assert_eq!(text(&merged), "--console --ws-port=7444", "from {line}");
        }
    }

    #[test]
    fn a_cluster_keeps_the_flags_not_held() {
        let set = held(&[("--ws-port", Some(Held::One("7444".into())))]);
        let merged = merge(&command(), &args("-vp 7331 --name x"), &set).unwrap();
        assert_eq!(text(&merged), "-v --name x --ws-port=7444");
        let set = held(&[("--verbose", Some(Held::Switch(false)))]);
        let merged = merge(&command(), &args("-vp 7331"), &set).unwrap();
        assert_eq!(text(&merged), "-p 7331");
        let merged = merge(&command(), &args("-vp7331"), &set).unwrap();
        assert_eq!(text(&merged), "-p7331");
    }

    #[test]
    fn switches_lists_and_off() {
        let set = held(&[
            ("--console-insecure", Some(Held::Switch(true))),
            ("--osc-port", None),
            (
                "--replay-pattern",
                Some(Held::Many(vec!["/a/**".into(), "/b/**".into()])),
            ),
        ]);
        let line = "--osc-port 9000 --replay-pattern /old/** --console";
        let merged = merge(&command(), &args(line), &set).unwrap();
        assert_eq!(
            text(&merged),
            "--console --console-insecure --replay-pattern=/a/** --replay-pattern=/b/**"
        );
        <crate::config::Cli as clap::Parser>::try_parse_from(
            std::iter::once(OsString::from("clasp-relay")).chain(merged),
        )
        .expect("the merged line parses");
    }

    #[test]
    fn a_value_that_looks_like_a_flag_stays_a_value() {
        let set = held(&[("--name", Some(Held::One("-odd name".into())))]);
        let merged = merge(&command(), &args("--console"), &set).unwrap();
        let cli = <crate::config::Cli as clap::Parser>::try_parse_from(
            std::iter::once(OsString::from("clasp-relay")).chain(merged),
        )
        .unwrap();
        assert_eq!(cli.name, "-odd name");
    }

    #[test]
    fn unknown_flags_and_wrong_kinds_are_refused() {
        let wrong = [
            held(&[("--no-such-flag", Some(Held::Switch(true)))]),
            held(&[("--port", Some(Held::One("1".into())))]),
            held(&[("--ws-port", Some(Held::Switch(true)))]),
            held(&[("--verbose", Some(Held::One("yes".into())))]),
            held(&[("ws-port", Some(Held::One("1".into())))]),
        ];
        for set in wrong {
            assert!(merge(&command(), &args(""), &set).is_err(), "{set:?}");
        }
    }

    #[test]
    fn everything_after_a_double_dash_is_left_alone() {
        let set = held(&[("--name", Some(Held::One("x".into())))]);
        let merged = merge(&command(), &args("--name a -- --name b"), &set).unwrap();
        assert_eq!(text(&merged), "--name=x -- --name b");
    }
}
